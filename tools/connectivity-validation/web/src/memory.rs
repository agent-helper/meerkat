//! Application-owned byte reservations, separate from Wasm linear/runtime heap.
use std::cell::Cell;
thread_local! { static LIVE: Cell<usize> = const {Cell::new(0)}; static PEAK: Cell<usize> = const {Cell::new(0)}; }
pub struct Reservation(usize);
pub fn reserve(n: usize) -> Result<Reservation, &'static str> {
    LIVE.with(|v| {
        let next = v.get().checked_add(n).ok_or("byte budget")?;
        if next > 128 * 1024 * 1024 {
            return Err("byte budget");
        };
        v.set(next);
        PEAK.with(|p| p.set(p.get().max(next)));
        Ok(Reservation(n))
    })
}
impl Drop for Reservation {
    fn drop(&mut self) {
        LIVE.with(|v| v.set(v.get() - self.0));
    }
}
#[wasm_bindgen::prelude::wasm_bindgen]
pub fn resource_memory() -> String {
    format!(
        "{{\"reservedBytes\":{},\"peakReservedBytes\":{},\"partitionLimit\":134217728}}",
        LIVE.with(Cell::get),
        PEAK.with(Cell::get)
    )
}

#[wasm_bindgen::prelude::wasm_bindgen]
pub fn wasm_linear_bytes() -> usize {
    #[cfg(target_arch = "wasm32")]
    {
        core::arch::wasm32::memory_size(0) * 65536
    }
    #[cfg(not(target_arch = "wasm32"))]
    {
        0
    }
}
