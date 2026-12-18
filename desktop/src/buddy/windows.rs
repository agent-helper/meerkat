//! Windows BLE transport. WinRT operations run on one MTA worker.
use super::{Event, Sender, display_text};
use std::{
    cell::RefCell,
    collections::HashSet,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::{mpsc, watch};
use windows::{
    Devices::{
        Bluetooth::{
            Advertisement::{
                BluetoothLEAdvertisementReceivedEventArgs, BluetoothLEAdvertisementWatcher,
                BluetoothLEAdvertisementWatcherStoppedEventArgs, BluetoothLEScanningMode,
            },
            BluetoothAdapter, BluetoothAddressType, BluetoothCacheMode, BluetoothConnectionStatus,
            BluetoothError, BluetoothLEDevice,
            GenericAttributeProfile::{
                GattCharacteristic, GattCharacteristicProperties,
                GattClientCharacteristicConfigurationDescriptorValue, GattCommunicationStatus,
                GattDeviceService, GattSession, GattSessionStatus,
                GattSessionStatusChangedEventArgs, GattValueChangedEventArgs, GattWriteOption,
            },
        },
        Enumeration::{
            DevicePairingProtectionLevel, DevicePairingResultStatus, DeviceUnpairingResultStatus,
        },
        Radios::{Radio, RadioKind, RadioState},
    },
    Foundation::TypedEventHandler,
    Storage::Streams::{DataReader, DataWriter, IBuffer},
    Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
    core::{GUID, IInspectable, Result as WinResult},
};

const SERVICE: GUID = GUID::from_u128(0xa66cf7ab_0750_4f81_be98_a610a9449360);
const RX: GUID = GUID::from_u128(0xa66cf7ab_0750_4f81_be98_a610a9449361);
const TX: GUID = GUID::from_u128(0xa66cf7ab_0750_4f81_be98_a610a9449362);
const CHUNK_SIZE: usize = 20;
const WRITE_QUEUE: usize = 256;

enum Command {
    Write(Vec<u8>),
    HandshakeDone,
    UnpairSystem(String),
}

struct Selection {
    generation: u64,
    target: Option<String>,
    searching: bool,
    pairing: bool,
    ready: Arc<AtomicBool>,
    commands: mpsc::Receiver<Command>,
}

pub(super) struct Native {
    events: Sender,
    selections: mpsc::UnboundedSender<Selection>,
    generation: Arc<AtomicU64>,
    active: RefCell<Option<Active>>,
}

struct Active {
    ready: Arc<AtomicBool>,
    commands: mpsc::Sender<Command>,
}

impl Native {
    pub(super) fn new(events: Sender) -> Self {
        let (selections, receiver) = mpsc::unbounded_channel();
        let generation = Arc::new(AtomicU64::new(0));
        let worker_events = events.clone();
        let worker_generation = generation.clone();
        if let Err(error) = std::thread::Builder::new()
            .name("meerkat-buddy".into())
            .spawn(move || worker(receiver, worker_events, worker_generation))
        {
            log::warn!("could not start Buddy worker: {error}");
        }
        Self {
            events,
            selections,
            generation,
            active: RefCell::new(None),
        }
    }

    pub(super) fn select(&self, target: Option<&str>, searching: bool, pairing: bool) -> u64 {
        let generation = self.generation.fetch_add(1, Ordering::AcqRel) + 1;
        self.replace(generation, target, searching, pairing);
        generation
    }

    fn replace(&self, generation: u64, target: Option<&str>, searching: bool, pairing: bool) {
        let (sender, commands) = mpsc::channel(WRITE_QUEUE);
        let ready = Arc::new(AtomicBool::new(false));
        *self.active.borrow_mut() = Some(Active {
            ready: ready.clone(),
            commands: sender,
        });
        if self
            .selections
            .send(Selection {
                generation,
                target: target.map(str::to_owned),
                searching,
                pairing,
                ready,
                commands,
            })
            .is_err()
            && (target.is_some() || searching)
        {
            emit(&self.events, generation, disconnected("unavailable"));
        }
    }

    pub(super) fn is_current(&self, generation: u64) -> bool {
        self.generation.load(Ordering::Acquire) == generation
            && self
                .active
                .borrow()
                .as_ref()
                .is_some_and(|active| active.ready.load(Ordering::Acquire))
    }

    pub(super) fn handshake_done(&self, generation: u64) {
        self.send(generation, Command::HandshakeDone);
    }

    pub(super) fn write(&self, generation: u64, data: &[u8]) {
        for chunk in data.chunks(CHUNK_SIZE) {
            self.send(generation, Command::Write(chunk.to_vec()));
        }
    }

    pub(super) fn unpair_system(&self, generation: u64, request_id: &str) -> bool {
        self.is_current(generation)
            && self.active.borrow().as_ref().is_some_and(|active| {
                active
                    .commands
                    .try_send(Command::UnpairSystem(request_id.to_owned()))
                    .is_ok()
            })
    }

    fn send(&self, generation: u64, command: Command) {
        if self.is_current(generation)
            && self
                .active
                .borrow()
                .as_ref()
                .is_some_and(|active| active.commands.try_send(command).is_err())
        {
            self.stop(generation, "disconnected");
        }
    }

    pub(super) fn reset(&self, generation: u64) {
        self.stop(generation, "handshake_failed");
    }

    fn stop(&self, generation: u64, reason: &'static str) {
        if advance(&self.generation, generation) {
            self.replace(generation + 1, None, false, false);
            emit(&self.events, generation + 1, disconnected(reason));
        }
    }
}

fn advance(generation: &AtomicU64, current: u64) -> bool {
    generation
        .compare_exchange(current, current + 1, Ordering::AcqRel, Ordering::Acquire)
        .is_ok()
}

fn emit(events: &Sender, generation: u64, event: Event) {
    events.send(generation, event);
}

fn disconnected(reason: &str) -> Event {
    Event::Disconnected(reason.into())
}

struct Apartment;

impl Apartment {
    fn initialize() -> WinResult<Self> {
        // This dedicated thread has no existing COM apartment.
        unsafe { RoInitialize(RO_INIT_MULTITHREADED)? };
        Ok(Self)
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}

fn worker(
    mut selections: mpsc::UnboundedReceiver<Selection>,
    events: Sender,
    generation: Arc<AtomicU64>,
) {
    let apartment = Apartment::initialize();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .build();
    if let (Ok(_apartment), Ok(runtime)) = (apartment, runtime) {
        runtime.block_on(async {
            let _radio = match tokio::time::timeout(
                Duration::from_secs(3),
                RadioMonitor::start(events.clone()),
            )
            .await
            {
                Ok(Ok(radio)) => Some(radio),
                Ok(Err(error)) => {
                    log::debug!("Could not watch the Bluetooth radio: {error}");
                    None
                }
                Err(_) => {
                    log::debug!("Timed out starting the Bluetooth radio watcher");
                    None
                }
            };
            let mut next = selections.recv().await;
            while let Some(mut selection) = next {
                let current = selection.generation;
                if current != generation.load(Ordering::Acquire)
                    || (!selection.searching && selection.target.is_none())
                {
                    next = selections.recv().await;
                    continue;
                }
                tokio::select! {
                    biased;
                    replacement = selections.recv() => next = replacement,
                    reason = run(&mut selection, &events) => {
                        selection.ready.store(false, Ordering::Release);
                        if advance(&generation, current) {
                            emit(&events, current + 1, disconnected(reason));
                        }
                        next = selections.recv().await;
                    }
                }
            }
        });
    } else {
        log::warn!("could not initialize Buddy WinRT worker");
        while let Some(selection) = selections.blocking_recv() {
            if (selection.searching || selection.target.is_some())
                && advance(&generation, selection.generation)
            {
                emit(
                    &events,
                    selection.generation + 1,
                    disconnected("unavailable"),
                );
            }
        }
    }
}

struct RadioMonitor {
    radio: Radio,
    token: i64,
}

impl RadioMonitor {
    async fn start(events: Sender) -> WinResult<Self> {
        let radio = match Self::default_radio().await {
            Ok(radio) => radio,
            Err(error) => Radio::GetRadiosAsync()?
                .await?
                .into_iter()
                .find(|radio| radio.Kind().ok() == Some(RadioKind::Bluetooth))
                .ok_or(error)?,
        };
        let last_state = Arc::new(Mutex::new(None));
        let report = move |radio: &Radio| {
            let mut last_state = last_state.lock().unwrap_or_else(|error| error.into_inner());
            let powered = match radio.State() {
                Ok(RadioState::On) => true,
                Ok(RadioState::Off | RadioState::Disabled) => false,
                _ => return,
            };
            if last_state.replace(powered) != Some(powered) {
                emit(&events, 0, Event::RadioChanged(powered));
            }
        };
        let handler = report.clone();
        let token = radio.StateChanged(&TypedEventHandler::<Radio, IInspectable>::new(
            move |radio, _| {
                if let Some(radio) = radio.as_ref() {
                    handler(radio);
                }
                Ok(())
            },
        ))?;
        report(&radio);
        Ok(Self { radio, token })
    }

    async fn default_radio() -> WinResult<Radio> {
        BluetoothAdapter::GetDefaultAsync()?
            .await?
            .GetRadioAsync()?
            .await
    }
}

impl Drop for RadioMonitor {
    fn drop(&mut self) {
        let _ = self.radio.RemoveStateChanged(self.token);
    }
}

async fn run(selection: &mut Selection, events: &Sender) -> &'static str {
    let generation = selection.generation;
    if selection.searching {
        emit(events, generation, Event::Status("searching".into()));
        let mut scan = match Scan::start(events.clone(), generation) {
            Ok(scan) => scan,
            Err(error) => return win_error("start scan", error, "unavailable"),
        };
        return scan.stopped.recv().await.unwrap_or("unavailable");
    }

    let Some(target) = selection.target.as_deref().and_then(DeviceAddress::parse) else {
        return "disconnected";
    };
    if !selection.pairing {
        emit(
            events,
            generation,
            Event::Status("waiting_for_device".into()),
        );
    }
    let (device, seen) = match target.open_when_available(selection.pairing).await {
        Ok(result) => result,
        Err(reason) => return reason,
    };
    if let Ok(name) = device.0.Name() {
        emit(
            events,
            generation,
            Event::Name(display_text(&name.to_string_lossy())),
        );
    }

    if selection.pairing {
        emit(events, generation, Event::Status("pairing".into()));
    }
    let pairing_failure = if selection.pairing {
        "handshake_failed"
    } else {
        "unavailable"
    };
    match tokio::time::timeout(
        Duration::from_secs(60),
        device.ensure_paired(selection.pairing),
    )
    .await
    {
        Ok(Ok(true)) => {}
        Ok(Ok(false)) if !selection.pairing => return "pairing_lost",
        Ok(Err(error)) => return win_error("check pairing", error, pairing_failure),
        _ => return pairing_failure,
    }

    // Keep the WinRT session alive through discovery, authentication and subscription.
    let _maintained_connection = if selection.pairing || seen {
        None
    } else {
        match target.wait_for_connection(&device).await {
            Ok(pending) => pending,
            Err(reason) => return reason,
        }
    };
    emit(events, generation, Event::Status("connecting".into()));
    let deadline = tokio::time::Instant::now() + Duration::from_secs(60);
    let mut link = match tokio::time::timeout_at(deadline, Link::subscribe(&device)).await {
        Ok(Ok(link)) => link,
        Ok(Err(LinkError::WinRt(error))) => {
            return win_error("subscribe", error, "handshake_failed");
        }
        Ok(Err(LinkError::Status(reason))) => return reason,
        Err(_) => return "handshake_failed",
    };
    selection.ready.store(true, Ordering::Release);
    emit(events, generation, Event::Subscribed);
    let mut handshake_done = false;
    loop {
        tokio::select! {
            biased;
            _ = link.disconnected.changed() => {
                return if handshake_done { "link_lost" } else { "handshake_failed" };
            }
            _ = tokio::time::sleep_until(deadline), if !handshake_done => {
                return "handshake_failed";
            }
            value = link.values.recv() => {
                let Some(value) = value else { return "disconnected" };
                emit(events, generation, Event::Bytes(value));
            }
            command = selection.commands.recv() => match command {
                Some(Command::HandshakeDone) => handshake_done = true,
                Some(Command::UnpairSystem(request_id)) => {
                    let removed = matches!(
                        tokio::time::timeout(Duration::from_secs(3), device.unpair()).await,
                        Ok(Ok(true))
                    );
                    emit(events, generation, Event::SystemPairingRemoved(request_id, removed));
                }
                Some(Command::Write(bytes)) => {
                    let result = tokio::select! {
                        biased;
                        _ = link.disconnected.changed() => {
                            return if handshake_done { "link_lost" } else { "handshake_failed" };
                        }
                        result = tokio::time::timeout(Duration::from_secs(10), write_chunk(&link.rx, &bytes)) => result,
                    };
                    match result {
                        Ok(Ok(true)) => {}
                        Ok(Err(error)) => return win_error("write", error, "disconnected"),
                        _ => return "disconnected",
                    }
                }
                None => return "disconnected",
            }
        }
    }
}

fn win_error(operation: &str, error: windows::core::Error, fallback: &'static str) -> &'static str {
    log::debug!("Buddy WinRT {operation}: {error}");
    if error.code() == windows::core::HRESULT(0x80070005u32 as i32) {
        "unauthorized"
    } else {
        fallback
    }
}

struct DeviceAddress {
    address: u64,
    kind: BluetoothAddressType,
}

impl DeviceAddress {
    fn id(&self) -> String {
        format!("win-ble:{}:{:012x}", self.kind.0, self.address)
    }

    fn parse(id: &str) -> Option<Self> {
        let (kind, address) = id.strip_prefix("win-ble:")?.split_once(':')?;
        let device = Self {
            address: u64::from_str_radix(address, 16).ok()?,
            kind: BluetoothAddressType(kind.parse().ok()?),
        };
        device.is_supported().then_some(device)
    }

    fn is_supported(&self) -> bool {
        self.address != 0
            && self.address <= 0xffff_ffff_ffff
            && matches!(
                self.kind,
                BluetoothAddressType::Public
                    | BluetoothAddressType::Random
                    | BluetoothAddressType::Unspecified
            )
    }

    async fn open_when_available(&self, pairing: bool) -> Result<(Device, bool), &'static str> {
        let mut seen = false;
        loop {
            let reason = match tokio::time::timeout(Duration::from_secs(15), self.open()).await {
                Ok(Ok(device)) => return Ok((Device(device), seen)),
                Ok(Err(error)) => win_error("open device", error, "disconnected"),
                Err(_) => "disconnected",
            };
            if pairing || seen || reason == "unauthorized" {
                return Err(reason);
            }
            self.wait_for_advertisement().await?;
            seen = true;
        }
    }

    async fn wait_for_connection(
        &self,
        device: &Device,
    ) -> Result<Option<PendingGatt>, &'static str> {
        let pending = match tokio::time::timeout(
            Duration::from_secs(15),
            PendingGatt::start(&device.0),
        )
        .await
        {
            Ok(Ok(pending)) => pending,
            Ok(Err(error)) => {
                if win_error("maintain connection", error, "unavailable") == "unauthorized" {
                    return Err("unauthorized");
                }
                None
            }
            Err(_) => None,
        };
        if let Some(pending) = &pending {
            pending
                .wait_until_active()
                .await
                .map_err(|error| win_error("wait for connection", error, "unavailable"))?;
        } else if device.0.ConnectionStatus().ok() != Some(BluetoothConnectionStatus::Connected) {
            self.wait_for_advertisement().await?;
        }
        Ok(pending)
    }

    async fn wait_for_advertisement(&self) -> Result<(), &'static str> {
        let address = self.address;
        let kind = self.kind;
        let (seen, mut discovered) = mpsc::channel(1);
        let mut scan = Scan::listen(move |device, _| {
            if device.address == address
                && (device.kind == kind
                    || device.kind == BluetoothAddressType::Unspecified
                    || kind == BluetoothAddressType::Unspecified)
            {
                let _ = seen.try_send(());
            }
            Ok(())
        })
        .map_err(|error| win_error("watch for saved Buddy", error, "unavailable"))?;
        tokio::select! {
            _ = discovered.recv() => Ok(()),
            reason = scan.stopped.recv() => Err(reason.unwrap_or("unavailable")),
        }
    }

    async fn open(&self) -> WinResult<BluetoothLEDevice> {
        let operation = if self.kind == BluetoothAddressType::Unspecified {
            BluetoothLEDevice::FromBluetoothAddressAsync(self.address)?
        } else {
            BluetoothLEDevice::FromBluetoothAddressWithBluetoothAddressTypeAsync(
                self.address,
                self.kind,
            )?
        };
        operation.await
    }
}

struct Scan {
    watcher: BluetoothLEAdvertisementWatcher,
    received: Option<i64>,
    stopped_token: Option<i64>,
    stopped: mpsc::Receiver<&'static str>,
}

impl Scan {
    fn start(events: Sender, generation: u64) -> WinResult<Self> {
        let found = Mutex::new(HashSet::new());
        Self::listen(move |address, args| {
            let id = address.id();
            let mut found = found.lock().unwrap_or_else(|error| error.into_inner());
            if found.len() < 32 && found.insert(id.clone()) {
                let name = args
                    .Advertisement()
                    .and_then(|advertisement| advertisement.LocalName())
                    .unwrap_or_default()
                    .to_string_lossy();
                let name = if name.is_empty() {
                    format!("Hey Buddy · {:04X}", address.address & 0xffff)
                } else {
                    display_text(&name)
                };
                emit(&events, generation, Event::Found(id, name));
            }
            Ok(())
        })
    }

    fn listen(
        on_device: impl Fn(DeviceAddress, &BluetoothLEAdvertisementReceivedEventArgs) -> WinResult<()>
        + Send
        + Sync
        + 'static,
    ) -> WinResult<Self> {
        let (stopped, receiver) = mpsc::channel(1);
        let mut scan = Self {
            watcher: BluetoothLEAdvertisementWatcher::new()?,
            received: None,
            stopped_token: None,
            stopped: receiver,
        };
        let watcher = &scan.watcher;
        watcher.SetScanningMode(BluetoothLEScanningMode::Active)?;
        watcher
            .AdvertisementFilter()?
            .Advertisement()?
            .ServiceUuids()?
            .Append(SERVICE)?;
        scan.received = Some(watcher.Received(&TypedEventHandler::<
            BluetoothLEAdvertisementWatcher,
            BluetoothLEAdvertisementReceivedEventArgs,
        >::new(move |_, args| {
            let Some(args) = args.as_ref() else {
                return Ok(());
            };
            let address = DeviceAddress {
                address: args.BluetoothAddress()?,
                // Older Windows 10 versions resolve the address type from the device cache.
                kind: args
                    .BluetoothAddressType()
                    .unwrap_or(BluetoothAddressType::Unspecified),
            };
            if address.is_supported() {
                on_device(address, args)?;
            }
            Ok(())
        }))?);
        scan.stopped_token = Some(watcher.Stopped(&TypedEventHandler::<
            BluetoothLEAdvertisementWatcher,
            BluetoothLEAdvertisementWatcherStoppedEventArgs,
        >::new(move |_, args| {
            let reason = match args.as_ref().and_then(|args| args.Error().ok()) {
                Some(BluetoothError::RadioNotAvailable | BluetoothError::DisabledByUser) => {
                    "powered_off"
                }
                Some(BluetoothError::DisabledByPolicy | BluetoothError::ConsentRequired) => {
                    "unauthorized"
                }
                Some(BluetoothError::NotSupported | BluetoothError::TransportNotSupported) => {
                    "unsupported"
                }
                _ => "unavailable",
            };
            let _ = stopped.try_send(reason);
            Ok(())
        }))?);
        watcher.Start()?;
        Ok(scan)
    }
}

impl Drop for Scan {
    fn drop(&mut self) {
        if let Some(token) = self.received {
            let _ = self.watcher.RemoveReceived(token);
        }
        if let Some(token) = self.stopped_token {
            let _ = self.watcher.RemoveStopped(token);
        }
        let _ = self.watcher.Stop();
    }
}

struct PendingGatt {
    session: GattSession,
    status_changed: watch::Receiver<()>,
    token: Option<i64>,
}

impl PendingGatt {
    async fn start(device: &BluetoothLEDevice) -> WinResult<Option<Self>> {
        let session = GattSession::FromDeviceIdAsync(&device.BluetoothDeviceId()?)?.await?;
        let (changed, status_changed) = watch::channel(());
        let mut pending = Self {
            session,
            status_changed,
            token: None,
        };
        if !pending.session.CanMaintainConnection()? {
            return Ok(None);
        }
        pending.token =
            Some(pending.session.SessionStatusChanged(&TypedEventHandler::<
                GattSession,
                GattSessionStatusChangedEventArgs,
            >::new(move |_, _| {
                changed.send_replace(());
                Ok(())
            }))?);
        pending.session.SetMaintainConnection(true)?;
        Ok(Some(pending))
    }

    async fn wait_until_active(&self) -> WinResult<()> {
        let mut status_changed = self.status_changed.clone();
        while self.session.SessionStatus()? != GattSessionStatus::Active {
            // This session owns the callback sender for as long as it is registered.
            if status_changed.changed().await.is_err() {
                return Err(windows::core::Error::from_hresult(windows::core::HRESULT(
                    0x80004005u32 as i32,
                )));
            }
        }
        Ok(())
    }
}

impl Drop for PendingGatt {
    fn drop(&mut self) {
        if let Some(token) = self.token {
            let _ = self.session.RemoveSessionStatusChanged(token);
            let _ = self.session.SetMaintainConnection(false);
        }
        let _ = self.session.Close();
    }
}

struct PendingPairing<F: FnOnce()>(Option<F>);

impl<F: FnOnce()> Drop for PendingPairing<F> {
    fn drop(&mut self) {
        if let Some(cancel) = self.0.take() {
            cancel();
        }
    }
}

struct Device(BluetoothLEDevice);

impl Device {
    async fn unpair(&self) -> WinResult<bool> {
        let result = self
            .0
            .DeviceInformation()?
            .Pairing()?
            .UnpairAsync()?
            .await?;
        Ok(matches!(
            result.Status()?,
            DeviceUnpairingResultStatus::Unpaired | DeviceUnpairingResultStatus::AlreadyUnpaired
        ))
    }

    async fn ensure_paired(&self, allow_prompt: bool) -> WinResult<bool> {
        let pairing = self.0.DeviceInformation()?.Pairing()?;
        if pairing.IsPaired()? {
            return Ok(true);
        }
        if !allow_prompt {
            return Ok(false);
        }
        let operation = pairing.PairWithProtectionLevelAsync(
            DevicePairingProtectionLevel::EncryptionAndAuthentication,
        )?;
        // Dropping the Rust future alone doesn't cancel a pending OS pairing prompt.
        let mut pending = PendingPairing(Some(|| {
            let _ = operation.Cancel();
        }));
        let result = operation.clone().await;
        pending.0 = None;
        let result = result?;
        Ok(matches!(
            result.Status()?,
            DevicePairingResultStatus::Paired | DevicePairingResultStatus::AlreadyPaired
        ))
    }
}

impl Drop for Device {
    fn drop(&mut self) {
        let _ = self.0.Close();
    }
}

struct Service(GattDeviceService);

impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.0.Close();
    }
}

enum LinkError {
    WinRt(windows::core::Error),
    Status(&'static str),
}

impl From<windows::core::Error> for LinkError {
    fn from(error: windows::core::Error) -> Self {
        Self::WinRt(error)
    }
}

fn require_gatt_success(status: GattCommunicationStatus) -> Result<(), LinkError> {
    match status {
        GattCommunicationStatus::Success => Ok(()),
        GattCommunicationStatus::Unreachable => Err(LinkError::Status("disconnected")),
        GattCommunicationStatus::AccessDenied => Err(LinkError::Status("unauthorized")),
        _ => Err(LinkError::Status("handshake_failed")),
    }
}

struct Link<'a> {
    device: &'a BluetoothLEDevice,
    _service: Service,
    rx: GattCharacteristic,
    tx: GattCharacteristic,
    value_token: Option<i64>,
    connection_token: Option<i64>,
    disconnected: watch::Receiver<bool>,
    values: mpsc::Receiver<Vec<u8>>,
}

impl<'a> Link<'a> {
    async fn subscribe(device: &'a Device) -> Result<Self, LinkError> {
        let device = &device.0;
        let services = device
            .GetGattServicesForUuidWithCacheModeAsync(SERVICE, BluetoothCacheMode::Uncached)?
            .await?;
        require_gatt_success(services.Status()?)?;
        let service = services
            .Services()?
            .into_iter()
            .next()
            .map(Service)
            .ok_or(LinkError::Status("handshake_failed"))?;
        let rx = characteristic(&service, RX, GattCharacteristicProperties::Write).await?;
        let tx = characteristic(
            &service,
            TX,
            GattCharacteristicProperties::Read | GattCharacteristicProperties::Notify,
        )
        .await?;
        let marker = tx
            .ReadValueWithCacheModeAsync(BluetoothCacheMode::Uncached)?
            .await?;
        require_gatt_success(marker.Status()?)?;
        if read_buffer(&marker.Value()?)? != b"1" {
            return Err(LinkError::Status("handshake_failed"));
        }
        let (disconnected, connection) = watch::channel(false);
        let (values, incoming) = mpsc::channel(256);
        let mut link = Self {
            device,
            _service: service,
            rx,
            tx,
            value_token: None,
            connection_token: None,
            disconnected: connection,
            values: incoming,
        };
        let connection = disconnected.clone();
        link.connection_token =
            Some(device.ConnectionStatusChanged(&TypedEventHandler::<
                BluetoothLEDevice,
                windows::core::IInspectable,
            >::new(move |device, _| {
                if device.as_ref().is_some_and(|device| {
                    device.ConnectionStatus().ok() == Some(BluetoothConnectionStatus::Disconnected)
                }) {
                    connection.send_replace(true);
                }
                Ok(())
            }))?);
        link.value_token = Some(link.tx.ValueChanged(&TypedEventHandler::<
            GattCharacteristic,
            GattValueChangedEventArgs,
        >::new(move |_, args| {
            if let Some(args) = args.as_ref()
                && args
                    .CharacteristicValue()
                    .and_then(|value| read_buffer(&value))
                    .map_or(true, |value| values.try_send(value).is_err())
            {
                disconnected.send_replace(true);
            }
            Ok(())
        }))?);
        let status = link
            .tx
            .WriteClientCharacteristicConfigurationDescriptorAsync(
                GattClientCharacteristicConfigurationDescriptorValue::Notify,
            )?
            .await?;
        require_gatt_success(status)?;
        if device.ConnectionStatus()? != BluetoothConnectionStatus::Connected
            || *link.disconnected.borrow()
        {
            return Err(LinkError::Status("disconnected"));
        }
        Ok(link)
    }
}

impl Drop for Link<'_> {
    fn drop(&mut self) {
        if let Some(token) = self.value_token {
            let _ = self.tx.RemoveValueChanged(token);
        }
        if let Some(token) = self.connection_token {
            let _ = self.device.RemoveConnectionStatusChanged(token);
        }
    }
}

async fn characteristic(
    service: &Service,
    id: GUID,
    flags: GattCharacteristicProperties,
) -> Result<GattCharacteristic, LinkError> {
    let result = service.0.GetCharacteristicsForUuidAsync(id)?.await?;
    require_gatt_success(result.Status()?)?;
    let characteristic = result
        .Characteristics()?
        .into_iter()
        .next()
        .ok_or(LinkError::Status("handshake_failed"))?;
    if characteristic.CharacteristicProperties()?.0 & flags.0 != flags.0 {
        return Err(LinkError::Status("handshake_failed"));
    }
    Ok(characteristic)
}

async fn write_chunk(rx: &GattCharacteristic, bytes: &[u8]) -> WinResult<bool> {
    let writer = DataWriter::new()?;
    writer.WriteBytes(bytes)?;
    let buffer = writer.DetachBuffer()?;
    let result = rx
        .WriteValueWithResultAndOptionAsync(&buffer, GattWriteOption::WriteWithResponse)?
        .await?;
    Ok(result.Status()? == GattCommunicationStatus::Success)
}

fn read_buffer(value: &IBuffer) -> WinResult<Vec<u8>> {
    let reader = DataReader::FromBuffer(value)?;
    let mut bytes = vec![0; reader.UnconsumedBufferLength()? as usize];
    reader.ReadBytes(&mut bytes)?;
    Ok(bytes)
}
