#import <CoreBluetooth/CoreBluetooth.h>
#import <Foundation/Foundation.h>
#include <stdint.h>
#include <stdbool.h>

typedef void (*BuddyCallback)(void *, uint64_t, int32_t, const uint8_t *, size_t);

enum {
    BuddyStatus, BuddyFound, BuddySubscribed, BuddyBytes, BuddyDisconnected, BuddyName
};

static NSString *BuddyFailure(NSError *error, NSString *fallback) {
    return [error.domain isEqualToString:CBErrorDomain] &&
        error.code == CBErrorPeerRemovedPairingInformation ? @"pairing_lost" : fallback;
}

@interface MeerkatBuddy : NSObject <CBCentralManagerDelegate, CBPeripheralDelegate>
@property(nonatomic) BuddyCallback callback;
@property(nonatomic) void *context;
@property(nonatomic) uint64_t generation;
@property(nonatomic) uint64_t timer;
@property(nonatomic) uint64_t writeTimer;
@property(nonatomic, strong) CBCentralManager *central;
@property(nonatomic, strong) CBUUID *serviceID;
@property(nonatomic, strong) CBUUID *rxID;
@property(nonatomic, strong) CBUUID *txID;
@property(nonatomic, strong) NSMutableDictionary<NSUUID *, CBPeripheral *> *found;
@property(nonatomic, strong) NSUUID *target;
@property(nonatomic, strong) CBPeripheral *knownPeripheral;
@property(nonatomic, strong) CBPeripheral *peripheral;
@property(nonatomic, strong) CBCharacteristic *rx;
@property(nonatomic, strong) CBCharacteristic *tx;
@property(nonatomic, strong) NSMutableArray<NSData *> *writes;
@property(nonatomic) BOOL searching;
@property(nonatomic) BOOL pairing;
@property(nonatomic) BOOL subscribed;
@property(nonatomic) BOOL ready;
@property(nonatomic) BOOL readingMarker;
@property(nonatomic) BOOL writing;
- (void)start;
- (void)reset;
- (void)fail:(NSString *)status;
- (void)report:(int32_t)event text:(NSString *)text;
- (void)sendNext;
- (void)discoverBuddyServices;
@end

@implementation MeerkatBuddy
- (instancetype)init {
    self = [super init];
    if (self) {
        _serviceID = [CBUUID UUIDWithString:@"a66cf7ab-0750-4f81-be98-a610a9449360"];
        _rxID = [CBUUID UUIDWithString:@"a66cf7ab-0750-4f81-be98-a610a9449361"];
        _txID = [CBUUID UUIDWithString:@"a66cf7ab-0750-4f81-be98-a610a9449362"];
        _found = [NSMutableDictionary dictionary];
        _writes = [NSMutableArray array];
    }
    return self;
}

- (void)emit:(int32_t)event data:(NSData *)data {
    if (self.callback) self.callback(self.context, self.generation, event, data.bytes, data.length);
}

- (void)report:(int32_t)event text:(NSString *)text {
    [self emit:event data:[text dataUsingEncoding:NSUTF8StringEncoding]];
}

- (void)reset {
    self.timer++;
    self.writeTimer++;
    self.generation++;
    [self.central stopScan];
    CBPeripheral *peripheral = self.peripheral;
    self.peripheral = nil;
    peripheral.delegate = nil;
    if (peripheral) [self.central cancelPeripheralConnection:peripheral];
    self.rx = nil;
    self.tx = nil;
    self.readingMarker = NO;
    self.subscribed = NO;
    self.ready = NO;
    self.writing = NO;
    [self.writes removeAllObjects];
    [self.found removeAllObjects];
}

- (void)fail:(NSString *)status {
    [self reset];
    [self report:BuddyDisconnected text:status];
}

- (void)start {
    if (!self.target && !self.searching) return;
    if (!self.central) {
        self.central = [[CBCentralManager alloc] initWithDelegate:self queue:dispatch_get_main_queue()
            options:@{CBCentralManagerOptionShowPowerAlertKey: @NO}];
        return;
    }
    if (self.central.state != CBManagerStatePoweredOn || self.peripheral) return;
    if (self.target) {
        CBPeripheral *peripheral = self.knownPeripheral ?:
            [self.central retrievePeripheralsWithIdentifiers:@[self.target]].firstObject;
        if (!peripheral && !self.pairing) {
            [self report:BuddyStatus text:@"waiting_for_device"];
            [self.central scanForPeripheralsWithServices:@[self.serviceID] options:nil];
            return;
        }
        if (!peripheral || peripheral.state == CBPeripheralStateDisconnecting ||
            peripheral.state == CBPeripheralStateConnecting) {
            [self report:BuddyDisconnected text:@"disconnected"];
            return;
        }
        self.knownPeripheral = peripheral;
        self.peripheral = peripheral;
        peripheral.delegate = self;
        if (peripheral.state == CBPeripheralStateConnected) {
            [self discoverBuddyServices];
        } else {
            [self report:BuddyStatus text:self.pairing ? @"connecting" : @"waiting_for_device"];
            [self.central connectPeripheral:peripheral options:nil];
            // Leave a saved Buddy's connection pending until it is back in range.
            if (self.pairing) {
                uint64_t token = ++self.timer;
                __weak MeerkatBuddy *weak = self;
                dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 15 * NSEC_PER_SEC), dispatch_get_main_queue(), ^{
                    MeerkatBuddy *buddy = weak;
                    if (buddy && buddy.timer == token) [buddy fail:@"disconnected"];
                });
            }
        }
        return;
    }
    [self report:BuddyStatus text:@"searching"];
    [self.central scanForPeripheralsWithServices:@[self.serviceID] options:nil];
}

- (void)centralManagerDidUpdateState:(CBCentralManager *)central {
    if (central.state == CBManagerStatePoweredOn) {
        [self start];
    } else if (self.target || self.searching) {
        NSString *status;
        switch (central.state) {
            case CBManagerStatePoweredOff: status = @"powered_off"; break;
            case CBManagerStateUnauthorized: status = @"unauthorized"; break;
            case CBManagerStateUnsupported: status = @"unsupported"; break;
            default: status = @"unavailable"; break;
        }
        [self fail:status];
    }
}

- (void)centralManager:(CBCentralManager *)central didDiscoverPeripheral:(CBPeripheral *)peripheral
    advertisementData:(NSDictionary<NSString *, id> *)advertisement RSSI:(NSNumber *)RSSI {
    if (!self.peripheral && [peripheral.identifier isEqual:self.target]) {
        [central stopScan];
        self.knownPeripheral = peripheral;
        [self start];
        return;
    }
    if (!self.target && self.searching && self.found.count < 32 && !self.found[peripheral.identifier]) {
        self.found[peripheral.identifier] = peripheral;
        NSString *name = advertisement[CBAdvertisementDataLocalNameKey] ?: peripheral.name ?: @"Hey Buddy";
        [self report:BuddyFound text:[NSString stringWithFormat:@"%@\n%@", peripheral.identifier.UUIDString, name]];
    }
}

- (void)centralManager:(CBCentralManager *)central didConnectPeripheral:(CBPeripheral *)peripheral {
    if (peripheral == self.peripheral && peripheral.state == CBPeripheralStateConnected) {
        [self discoverBuddyServices];
    }
}

- (void)discoverBuddyServices {
    [self report:BuddyStatus text:@"connecting"];
    if (self.peripheral.name.length > 0) [self report:BuddyName text:self.peripheral.name];
    [self.peripheral discoverServices:@[self.serviceID]];
    uint64_t token = ++self.timer;
    __weak MeerkatBuddy *weak = self;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 60 * NSEC_PER_SEC), dispatch_get_main_queue(), ^{
        MeerkatBuddy *buddy = weak;
        if (buddy && buddy.timer == token) [buddy fail:@"handshake_failed"];
    });
}

- (void)centralManager:(CBCentralManager *)central didFailToConnectPeripheral:(CBPeripheral *)peripheral
    error:(NSError *)error {
    if (peripheral != self.peripheral) return;
    if (error) NSLog(@"[Buddy] connect: %@ (%ld)", error.domain, (long)error.code);
    [self fail:BuddyFailure(error, @"disconnected")];
}

- (void)centralManager:(CBCentralManager *)central didDisconnectPeripheral:(CBPeripheral *)peripheral
    error:(NSError *)error {
    if (peripheral != self.peripheral) return;
    if (error) NSLog(@"[Buddy] disconnect: %@ (%ld)", error.domain, (long)error.code);
    [self fail:BuddyFailure(error, self.ready ? @"link_lost" : @"disconnected")];
}

- (void)peripheral:(CBPeripheral *)peripheral didModifyServices:(NSArray<CBService *> *)services {
    if (peripheral != self.peripheral) return;
    for (CBService *service in services) {
        if ([service.UUID isEqual:self.serviceID]) {
            [self fail:@"disconnected"];
            return;
        }
    }
}

- (void)peripheral:(CBPeripheral *)peripheral didDiscoverServices:(NSError *)error {
    if (peripheral != self.peripheral) return;
    if (!error) {
        for (CBService *service in peripheral.services) {
            if ([service.UUID isEqual:self.serviceID]) {
                [peripheral discoverCharacteristics:@[self.rxID, self.txID] forService:service];
                return;
            }
        }
    }
    [self fail:@"handshake_failed"];
}

- (void)peripheral:(CBPeripheral *)peripheral didDiscoverCharacteristicsForService:(CBService *)service
    error:(NSError *)error {
    if (peripheral != self.peripheral) return;
    for (CBCharacteristic *characteristic in service.characteristics) {
        if ([characteristic.UUID isEqual:self.rxID]) self.rx = characteristic;
        if ([characteristic.UUID isEqual:self.txID]) self.tx = characteristic;
    }
    if (error || !(self.rx.properties & CBCharacteristicPropertyWrite) ||
        !(self.tx.properties & CBCharacteristicPropertyRead) ||
        !(self.tx.properties & CBCharacteristicPropertyNotify)) {
        [self fail:@"handshake_failed"];
        return;
    }
    [self report:BuddyStatus text:@"pairing"];
    self.readingMarker = YES;
    [peripheral readValueForCharacteristic:self.tx];
}

- (void)peripheral:(CBPeripheral *)peripheral didUpdateValueForCharacteristic:(CBCharacteristic *)characteristic
    error:(NSError *)error {
    if (peripheral != self.peripheral || characteristic != self.tx) return;
    if (error) {
        NSLog(@"[Buddy] read TX: %@ (%ld)", error.domain, (long)error.code);
        [self fail:BuddyFailure(error, @"handshake_failed")];
    } else if (self.readingMarker) {
        self.readingMarker = NO;
        if ([characteristic.value isEqualToData:[@"1" dataUsingEncoding:NSASCIIStringEncoding]]) {
            [peripheral setNotifyValue:YES forCharacteristic:characteristic];
        } else {
            [self fail:@"handshake_failed"];
        }
    } else if (self.subscribed) {
        [self emit:BuddyBytes data:characteristic.value];
    }
}

- (void)peripheral:(CBPeripheral *)peripheral didUpdateNotificationStateForCharacteristic:(CBCharacteristic *)characteristic
    error:(NSError *)error {
    if (peripheral != self.peripheral || characteristic != self.tx) return;
    if (error || !characteristic.isNotifying) {
        [self fail:@"handshake_failed"];
        return;
    }
    self.subscribed = YES;
    [self emit:BuddySubscribed data:nil];
}

- (void)sendNext {
    if (!self.subscribed || self.writing || !self.writes.count) return;
    NSData *data = self.writes.firstObject;
    [self.writes removeObjectAtIndex:0];
    self.writing = YES;
    [self.peripheral writeValue:data forCharacteristic:self.rx type:CBCharacteristicWriteWithResponse];
    uint64_t token = ++self.writeTimer;
    __weak MeerkatBuddy *weak = self;
    dispatch_after(dispatch_time(DISPATCH_TIME_NOW, 10 * NSEC_PER_SEC), dispatch_get_main_queue(), ^{
        MeerkatBuddy *buddy = weak;
        if (buddy && buddy.writeTimer == token) [buddy fail:@"disconnected"];
    });
}

- (void)peripheral:(CBPeripheral *)peripheral didWriteValueForCharacteristic:(CBCharacteristic *)characteristic
    error:(NSError *)error {
    if (peripheral != self.peripheral || characteristic != self.rx) return;
    if (error) {
        [self fail:@"disconnected"];
    } else {
        self.writeTimer++;
        self.writing = NO;
        [self sendNext];
    }
}
@end

void *meerkat_buddy_create(BuddyCallback callback, void *context) {
    MeerkatBuddy *buddy = [[MeerkatBuddy alloc] init];
    buddy.callback = callback;
    buddy.context = context;
    return (__bridge_retained void *)buddy;
}

void meerkat_buddy_destroy(void *handle) {
    MeerkatBuddy *buddy = (__bridge_transfer MeerkatBuddy *)handle;
    buddy.callback = NULL;
    buddy.central.delegate = nil;
    [buddy reset];
}

uint64_t meerkat_buddy_select(void *handle, const char *identifier, bool searching, bool pairing) {
    MeerkatBuddy *buddy = (__bridge MeerkatBuddy *)handle;
    NSUUID *target = identifier ? [[NSUUID alloc] initWithUUIDString:@(identifier)] : nil;
    CBPeripheral *known = target ? buddy.found[target] : nil;
    if ([buddy.knownPeripheral.identifier isEqual:target]) known = buddy.knownPeripheral;
    [buddy reset];
    buddy.target = target;
    buddy.knownPeripheral = known;
    buddy.searching = searching;
    buddy.pairing = pairing;
    if (buddy.central && buddy.central.state != CBManagerStatePoweredOn) {
        [buddy centralManagerDidUpdateState:buddy.central];
    } else {
        [buddy start];
    }
    return buddy.generation;
}

bool meerkat_buddy_is_current(void *handle, uint64_t generation) {
    MeerkatBuddy *buddy = (__bridge MeerkatBuddy *)handle;
    return buddy.generation == generation && buddy.subscribed &&
        buddy.peripheral.state == CBPeripheralStateConnected;
}

void meerkat_buddy_handshake_done(void *handle, uint64_t generation) {
    MeerkatBuddy *buddy = (__bridge MeerkatBuddy *)handle;
    if (buddy.generation == generation) {
        buddy.timer++;
        buddy.ready = YES;
    }
}

void meerkat_buddy_reset(void *handle, uint64_t generation) {
    MeerkatBuddy *buddy = (__bridge MeerkatBuddy *)handle;
    if (buddy.generation == generation) [buddy fail:@"handshake_failed"];
}

void meerkat_buddy_write(void *handle, uint64_t generation, const uint8_t *bytes, size_t length) {
    MeerkatBuddy *buddy = (__bridge MeerkatBuddy *)handle;
    if (buddy.generation != generation || !buddy.subscribed) return;
    if (buddy.writes.count + (length + 19) / 20 > 256) {
        [buddy fail:@"disconnected"];
        return;
    }
    for (size_t offset = 0; offset < length; offset += 20) {
        [buddy.writes addObject:[NSData dataWithBytes:bytes + offset length:MIN(20, length - offset)]];
    }
    [buddy sendNext];
}
