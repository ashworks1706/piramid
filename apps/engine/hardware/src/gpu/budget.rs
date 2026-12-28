//! Device memory budget split into pools for weights, kv cache and vectors, or shared by all three.

// the problem: weights, kv cache and vectors all want the same memory. if everybody just takes,
// the last one gets an out of memory error in the middle of a request. so this is like a bank
// account: first ask here, then allocate.
//
// important: this doesnt allocate anything, its only the numbers. if some code forgets to ask, we
// dont know about it.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use crate::gpu::error::{GpuError, GpuResult};

/// What device memory is being claimed for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MemoryPool {
    /// Model weights.
    Weights,
    /// The attention key/value cache.
    KvCache,
    /// Stored vectors and scoring buffers uploaded for search.
    Vectors,
}

impl MemoryPool {
    /// Every pool, in reporting order.
    pub const ALL: [MemoryPool; 3] = [
        MemoryPool::Weights,
        MemoryPool::KvCache,
        MemoryPool::Vectors,
    ];

    /// Stable lowercase name.
    pub fn as_str(&self) -> &'static str {
        match self {
            MemoryPool::Weights => "weights",
            MemoryPool::KvCache => "kv_cache",
            MemoryPool::Vectors => "vectors",
        }
    }

    fn index(self) -> usize {
        match self {
            MemoryPool::Weights => 0,
            MemoryPool::KvCache => 1,
            MemoryPool::Vectors => 2,
        }
    }
}

/// Shares of the usable budget for weights, key/value cache and stored vectors.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PoolShares {
    /// Share for model weights.
    pub weights: f32,
    /// Share for the key/value cache.
    pub kv_cache: f32,
    /// Share for stored vectors and scoring buffers.
    pub vectors: f32,
}

/// How much device memory the process may use and how it is divided.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BudgetSettings {
    /// Upper bound on bytes to claim. None is the whole device.
    pub limit_bytes: Option<u64>,
    /// Bytes held back from the budget for fragmentation and library workspaces.
    pub reserve_bytes: u64,
    /// Division between pools. None lets every pool draw from one shared budget.
    pub shares: Option<PoolShares>,
}

/// One pool's capacity and use at a moment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolUsage {
    /// The pool.
    pub pool: MemoryPool,
    /// Bytes the pool may hold. Under a shared budget, the whole budget.
    pub capacity_bytes: u64,
    /// Bytes reserved in the pool.
    pub used_bytes: u64,
}

#[derive(Debug)]
struct Accounts {
    usable_bytes: u64,
    is_shared: bool,
    // one entry per pool, in the order of MemoryPool::index.
    capacity_bytes: [u64; 3],
    used_bytes: [AtomicU64; 3],
    total_used_bytes: AtomicU64,
}

impl Accounts {
    // shared: everybody takes from the same pot, so the total is what counts. split: every pool
    // has its own pot. after this function nobody has to ask which of the two it is.
    /// The counter a pool draws from, and the most that counter may reach.
    fn counter_and_limit(&self, pool: MemoryPool) -> (&AtomicU64, u64) {
        if self.is_shared {
            (&self.total_used_bytes, self.usable_bytes)
        } else {
            (
                &self.used_bytes[pool.index()],
                self.capacity_bytes[pool.index()],
            )
        }
    }

    /// The other counter, the one no limit is held against. It is only there to be reported.
    fn reporting_counter(&self, pool: MemoryPool) -> &AtomicU64 {
        if self.is_shared {
            &self.used_bytes[pool.index()]
        } else {
            &self.total_used_bytes
        }
    }
}

/// The device memory budget of one device, shared by everything that allocates on it.
#[derive(Debug, Clone)]
pub struct DeviceBudget {
    accounts: Arc<Accounts>,
}

// like a library card for bytes. as long as you hold it, they are yours. drop it and they go
// back, so there is no "release" that somebody can forget.
/// Bytes held in a pool, returned when dropped.
#[derive(Debug)]
#[must_use = "the bytes are returned as soon as the reservation is dropped"]
pub struct Reservation {
    accounts: Arc<Accounts>,
    pool: MemoryPool,
    bytes: u64,
}

impl Reservation {
    /// Bytes held.
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// The pool the bytes are held in.
    pub fn pool(&self) -> MemoryPool {
        self.pool
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        self.accounts.used_bytes[self.pool.index()].fetch_sub(self.bytes, Ordering::Relaxed);
        self.accounts
            .total_used_bytes
            .fetch_sub(self.bytes, Ordering::Relaxed);
    }
}

/// Divide the usable bytes between the pools, refusing shares that give away more than there is.
fn split_by_shares(usable_bytes: u64, shares: PoolShares) -> GpuResult<[u64; 3]> {
    let shares = [shares.weights, shares.kv_cache, shares.vectors];
    let each_is_valid = shares.iter().all(|share| (0.0..=1.0).contains(share));
    // a tiny bit over 1.0 is fine, thats only float rounding.
    let sum_is_valid = shares.iter().sum::<f32>() <= 1.0 + 1e-6;
    if !each_is_valid || !sum_is_valid {
        return Err(GpuError::Allocation(format!(
            "pool shares {shares:?} must each be within 0 and 1 and sum to at most 1"
        )));
    }
    Ok(shares.map(|share| (usable_bytes as f64 * f64::from(share)) as u64))
}

impl DeviceBudget {
    /// A budget over a device holding total_bytes.
    pub fn new(total_bytes: u64, settings: BudgetSettings) -> GpuResult<Self> {
        let ceiling = settings
            .limit_bytes
            .map_or(total_bytes, |limit| limit.min(total_bytes));
        let usable_bytes = ceiling.checked_sub(settings.reserve_bytes).ok_or_else(|| {
            GpuError::Allocation(format!(
                "reserve of {} bytes exceeds the {ceiling} byte budget",
                settings.reserve_bytes
            ))
        })?;
        let capacity_bytes = match settings.shares {
            // no shares -> everybody takes from the same pot, first come first served.
            None => [usable_bytes; 3],
            Some(shares) => split_by_shares(usable_bytes, shares)?,
        };
        Ok(Self {
            accounts: Arc::new(Accounts {
                usable_bytes,
                is_shared: settings.shares.is_none(),
                capacity_bytes,
                used_bytes: [AtomicU64::new(0), AtomicU64::new(0), AtomicU64::new(0)],
                total_used_bytes: AtomicU64::new(0),
            }),
        })
    }

    /// Bytes the budget covers after the reserve.
    pub fn usable_bytes(&self) -> u64 {
        self.accounts.usable_bytes
    }

    /// Whether every pool draws from one shared budget.
    pub fn is_shared(&self) -> bool {
        self.accounts.is_shared
    }

    /// Bytes a pool can still take.
    pub fn available(&self, pool: MemoryPool) -> u64 {
        let (counter, limit) = self.accounts.counter_and_limit(pool);
        limit.saturating_sub(counter.load(Ordering::Relaxed))
    }

    /// Hold bytes in a pool, or refuse when the pool cannot take them.
    pub fn reserve(&self, pool: MemoryPool, bytes: u64) -> GpuResult<Reservation> {
        let (counter, limit) = self.accounts.counter_and_limit(pool);
        let mut current = counter.load(Ordering::Relaxed);
        loop {
            let Some(next) = current.checked_add(bytes).filter(|next| *next <= limit) else {
                return Err(GpuError::Allocation(format!(
                    "{bytes} bytes requested from the {} pool with {} available",
                    pool.as_str(),
                    limit.saturating_sub(current)
                )));
            };
            // why not just "check if it fits, then add"? because two threads can check at the
            // same time, both see 10 GB free, and both take 8. so we say: change it from current
            // to next, but only if its still current. if somebody was faster, take the new number
            // and try again.
            match counter.compare_exchange_weak(current, next, Ordering::Relaxed, Ordering::Relaxed)
            {
                Ok(_) => break,
                Err(actual) => current = actual,
            }
        }
        self.accounts
            .reporting_counter(pool)
            .fetch_add(bytes, Ordering::Relaxed);
        Ok(Reservation {
            accounts: Arc::clone(&self.accounts),
            pool,
            bytes,
        })
    }

    /// Capacity and use of every pool.
    pub fn usage(&self) -> Vec<PoolUsage> {
        MemoryPool::ALL
            .iter()
            .map(|&pool| PoolUsage {
                pool,
                capacity_bytes: self.accounts.capacity_bytes[pool.index()],
                used_bytes: self.accounts.used_bytes[pool.index()].load(Ordering::Relaxed),
            })
            .collect()
    }
}
