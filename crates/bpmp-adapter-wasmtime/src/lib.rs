//! Sandboxed in-process execution for versioned BPMP WebAssembly workers.

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use anyhow::Error;
use bpmp_domain_core::LocalWasmPolicy;
use sha2::{Digest as _, Sha256};
use thiserror::Error;
use wasmtime::{Config, Engine, Module, ResourceLimiter, Store, Trap};

/// Immutable host/guest protocol version. Changes require a new ABI contract.
pub const BPMP_WASM_ABI_VERSION: i32 = 1;

const ABI_VERSION_EXPORT: &str = "bpmp_abi_version";
const ALLOC_EXPORT: &str = "bpmp_alloc";
const RUN_EXPORT: &str = "bpmp_run";
const MEMORY_EXPORT: &str = "memory";

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct WasmWorkerConfig {
    pub max_wasm_stack_bytes: usize,
}

impl WasmWorkerConfig {
    /// Validates process-level Wasmtime configuration.
    ///
    /// # Errors
    ///
    /// Returns [`WasmConfigError`] when a required bound is zero.
    pub fn validate(&self) -> Result<(), WasmConfigError> {
        positive(self.max_wasm_stack_bytes, "max_wasm_stack_bytes")
    }
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct WasmExecutionLimits {
    pub max_module_bytes: usize,
    pub max_input_bytes: usize,
    pub max_output_bytes: usize,
    pub max_memory_bytes: usize,
    pub max_table_elements: usize,
    pub max_instances: usize,
    pub max_tables: usize,
    pub max_memories: usize,
    pub fuel: u64,
}

impl WasmExecutionLimits {
    /// Validates all per-execution resource bounds.
    ///
    /// # Errors
    ///
    /// Returns [`WasmConfigError`] for zero values or ABI-incompatible payload bounds.
    pub fn validate(&self) -> Result<(), WasmConfigError> {
        positive(self.max_module_bytes, "max_module_bytes")?;
        positive(self.max_input_bytes, "max_input_bytes")?;
        positive(self.max_output_bytes, "max_output_bytes")?;
        positive(self.max_memory_bytes, "max_memory_bytes")?;
        positive(self.max_table_elements, "max_table_elements")?;
        positive(self.max_instances, "max_instances")?;
        positive(self.max_tables, "max_tables")?;
        positive(self.max_memories, "max_memories")?;
        if self.fuel == 0 {
            return Err(WasmConfigError::NonPositive("fuel"));
        }
        for (field, value) in [
            ("max_input_bytes", self.max_input_bytes),
            ("max_output_bytes", self.max_output_bytes),
        ] {
            if value > i32::MAX as usize {
                return Err(WasmConfigError::AbiLengthExceeded(field));
            }
        }
        Ok(())
    }
}

fn positive(value: usize, field: &'static str) -> Result<(), WasmConfigError> {
    if value == 0 {
        Err(WasmConfigError::NonPositive(field))
    } else {
        Ok(())
    }
}

#[derive(Debug, Error, Clone, Eq, PartialEq)]
pub enum WasmConfigError {
    #[error("WASM configuration value {0} must be greater than zero")]
    NonPositive(&'static str),
    #[error("WASM configuration value {0} exceeds the ABI i32 length range")]
    AbiLengthExceeded(&'static str),
    #[error("WASM configuration value {0} exceeds this platform's address range")]
    PlatformRangeExceeded(&'static str),
}

impl TryFrom<&LocalWasmPolicy> for WasmWorkerConfig {
    type Error = WasmConfigError;

    fn try_from(policy: &LocalWasmPolicy) -> Result<Self, Self::Error> {
        let config = Self {
            max_wasm_stack_bytes: platform_size(
                policy.max_wasm_stack_bytes,
                "max_wasm_stack_bytes",
            )?,
        };
        config.validate()?;
        Ok(config)
    }
}

impl TryFrom<&LocalWasmPolicy> for WasmExecutionLimits {
    type Error = WasmConfigError;

    fn try_from(policy: &LocalWasmPolicy) -> Result<Self, Self::Error> {
        let limits = Self {
            max_module_bytes: platform_size(policy.max_module_bytes, "max_module_bytes")?,
            max_input_bytes: platform_size(policy.max_input_bytes, "max_input_bytes")?,
            max_output_bytes: platform_size(policy.max_output_bytes, "max_output_bytes")?,
            max_memory_bytes: platform_size(policy.max_memory_bytes, "max_memory_bytes")?,
            max_table_elements: platform_count(policy.max_table_elements, "max_table_elements")?,
            max_instances: platform_count(policy.max_instances, "max_instances")?,
            max_tables: platform_count(policy.max_tables, "max_tables")?,
            max_memories: platform_count(policy.max_memories, "max_memories")?,
            fuel: policy.fuel,
        };
        limits.validate()?;
        Ok(limits)
    }
}

fn platform_size(value: u64, field: &'static str) -> Result<usize, WasmConfigError> {
    usize::try_from(value).map_err(|_| WasmConfigError::PlatformRangeExceeded(field))
}

fn platform_count(value: u32, field: &'static str) -> Result<usize, WasmConfigError> {
    usize::try_from(value).map_err(|_| WasmConfigError::PlatformRangeExceeded(field))
}

pub struct WasmtimeWorker {
    engine: Engine,
}

pub struct CompiledWasmModule {
    module: Module,
}

impl WasmtimeWorker {
    /// Builds a synchronous Wasmtime engine with fuel metering enabled.
    ///
    /// # Errors
    ///
    /// Returns [`WasmWorkerError`] when configuration is invalid or Wasmtime
    /// rejects the process-level engine configuration.
    pub fn new(config: &WasmWorkerConfig) -> Result<Self, WasmWorkerError> {
        config.validate()?;
        let mut wasmtime = Config::new();
        wasmtime.consume_fuel(true);
        wasmtime.max_wasm_stack(config.max_wasm_stack_bytes);
        let engine = Engine::new(&wasmtime).map_err(|_| WasmWorkerError::RuntimeConfiguration)?;
        Ok(Self { engine })
    }

    /// Compiles a bounded untrusted WebAssembly binary.
    ///
    /// # Errors
    ///
    /// Returns [`WasmWorkerError::ModuleTooLarge`] before compilation when the
    /// configured bound is exceeded, or [`WasmWorkerError::InvalidModule`] for
    /// malformed/unsupported WebAssembly.
    pub fn compile(
        &self,
        wasm: &[u8],
        limits: &WasmExecutionLimits,
    ) -> Result<CompiledWasmModule, WasmWorkerError> {
        limits.validate()?;
        if wasm.len() > limits.max_module_bytes {
            return Err(WasmWorkerError::ModuleTooLarge {
                actual: wasm.len(),
                configured_limit: limits.max_module_bytes,
            });
        }
        let module = Module::new(&self.engine, wasm).map_err(|_| WasmWorkerError::InvalidModule)?;
        Ok(CompiledWasmModule { module })
    }

    /// Executes the BPMP ABI v1 entry point in an isolated store.
    ///
    /// The adapter provides no WASI or host imports. Input is written once into
    /// guest linear memory; output is copied once when it crosses back into the host.
    ///
    /// # Errors
    ///
    /// Returns a typed [`WasmWorkerError`] for invalid ABI, resource exhaustion,
    /// traps, and unsafe guest memory ranges. Guest details/backtraces are not exposed.
    pub fn execute(
        &self,
        module: &CompiledWasmModule,
        input: &[u8],
        limits: &WasmExecutionLimits,
    ) -> Result<Vec<u8>, WasmWorkerError> {
        limits.validate()?;
        if input.len() > limits.max_input_bytes {
            return Err(WasmWorkerError::InputTooLarge {
                actual: input.len(),
                configured_limit: limits.max_input_bytes,
            });
        }

        let mut store = Store::new(&self.engine, ExecutionState::new(limits));
        store.limiter(|state| state);
        store
            .set_fuel(limits.fuel)
            .map_err(|_| WasmWorkerError::RuntimeConfiguration)?;
        let instance = wasmtime::Instance::new(&mut store, &module.module, &[])
            .map_err(|error| classify_instantiation_error(&error))?;
        let abi_version = instance
            .get_typed_func::<(), i32>(&mut store, ABI_VERSION_EXPORT)
            .map_err(|_| WasmWorkerError::MissingOrInvalidExport(ABI_VERSION_EXPORT))?
            .call(&mut store, ())
            .map_err(|error| classify_execution_error(&error))?;
        if abi_version != BPMP_WASM_ABI_VERSION {
            return Err(WasmWorkerError::UnsupportedAbiVersion(abi_version));
        }
        let memory = instance
            .get_memory(&mut store, MEMORY_EXPORT)
            .ok_or(WasmWorkerError::MissingOrInvalidExport(MEMORY_EXPORT))?;
        let allocate = instance
            .get_typed_func::<i32, i32>(&mut store, ALLOC_EXPORT)
            .map_err(|_| WasmWorkerError::MissingOrInvalidExport(ALLOC_EXPORT))?;
        let run = instance
            .get_typed_func::<(i32, i32), (i32, i32)>(&mut store, RUN_EXPORT)
            .map_err(|_| WasmWorkerError::MissingOrInvalidExport(RUN_EXPORT))?;

        let input_length =
            i32::try_from(input.len()).map_err(|_| WasmWorkerError::InvalidGuestMemoryRange)?;
        let input_offset = allocate
            .call(&mut store, input_length)
            .map_err(|error| classify_execution_error(&error))?;
        let input_range = guest_range(input_offset, input_length, memory.data_size(&store))?;
        memory
            .write(&mut store, input_range.start, input)
            .map_err(|_| WasmWorkerError::InvalidGuestMemoryRange)?;

        let (output_offset, output_length) = run
            .call(&mut store, (input_offset, input_length))
            .map_err(|error| classify_execution_error(&error))?;
        let output_length_usize =
            usize::try_from(output_length).map_err(|_| WasmWorkerError::InvalidGuestMemoryRange)?;
        if output_length_usize > limits.max_output_bytes {
            return Err(WasmWorkerError::OutputTooLarge {
                actual: output_length_usize,
                configured_limit: limits.max_output_bytes,
            });
        }
        let output_range = guest_range(output_offset, output_length, memory.data_size(&store))?;
        Ok(memory.data(&store)[output_range].to_vec())
    }
}

struct CachedModuleEntry {
    module: Arc<CompiledWasmModule>,
    inserted_seq: u64,
}

/// Thread-safe bounded cache of pre-compiled WebAssembly modules bound to a single
/// [`WasmtimeWorker`] engine.
pub struct WasmModuleCache {
    worker: WasmtimeWorker,
    max_entries: usize,
    entries: RwLock<BTreeMap<[u8; 32], CachedModuleEntry>>,
    insert_sequence: AtomicU64,
    compilation_count: AtomicU64,
}

impl WasmModuleCache {
    /// Creates a module cache with its own [`WasmtimeWorker`] engine.
    ///
    /// # Errors
    ///
    /// Returns [`WasmWorkerError`] if `max_entries == 0` or the engine config is invalid.
    pub fn new(config: &WasmWorkerConfig, max_entries: usize) -> Result<Self, WasmWorkerError> {
        positive(max_entries, "max_entries")?;
        let worker = WasmtimeWorker::new(config)?;
        Ok(Self {
            worker,
            max_entries,
            entries: RwLock::new(BTreeMap::new()),
            insert_sequence: AtomicU64::new(0),
            compilation_count: AtomicU64::new(0),
        })
    }

    /// Returns a cached compiled module for `wasm` or compiles and caches it once.
    ///
    /// # Errors
    ///
    /// Returns [`WasmWorkerError`] when limits are exceeded or compilation fails.
    pub fn get_or_compile(
        &self,
        wasm: &[u8],
        limits: &WasmExecutionLimits,
    ) -> Result<Arc<CompiledWasmModule>, WasmWorkerError> {
        limits.validate()?;
        if wasm.len() > limits.max_module_bytes {
            return Err(WasmWorkerError::ModuleTooLarge {
                actual: wasm.len(),
                configured_limit: limits.max_module_bytes,
            });
        }
        let digest: [u8; 32] = Sha256::digest(wasm).into();
        if let Some(existing) = self
            .entries
            .read()
            .map_err(|_| WasmWorkerError::RuntimeConfiguration)?
            .get(&digest)
            .map(|entry| Arc::clone(&entry.module))
        {
            return Ok(existing);
        }

        let compiled = Arc::new(self.worker.compile(wasm, limits)?);
        let mut guard = self
            .entries
            .write()
            .map_err(|_| WasmWorkerError::RuntimeConfiguration)?;
        if let Some(existing) = guard.get(&digest).map(|entry| Arc::clone(&entry.module)) {
            return Ok(existing);
        }
        if guard.len() >= self.max_entries
            && let Some(oldest_key) = guard
                .iter()
                .min_by_key(|(_, entry)| entry.inserted_seq)
                .map(|(key, _)| *key)
        {
            guard.remove(&oldest_key);
        }
        let seq = self.insert_sequence.fetch_add(1, Ordering::Relaxed);
        self.compilation_count.fetch_add(1, Ordering::Relaxed);
        guard.insert(
            digest,
            CachedModuleEntry {
                module: Arc::clone(&compiled),
                inserted_seq: seq,
            },
        );
        Ok(compiled)
    }

    /// Compiles (if uncached) and executes `wasm` in an isolated store.
    ///
    /// # Errors
    ///
    /// Returns [`WasmWorkerError`] on compilation, ABI, resource, or trap failures.
    pub fn execute_bytes(
        &self,
        wasm: &[u8],
        input: &[u8],
        limits: &WasmExecutionLimits,
    ) -> Result<Vec<u8>, WasmWorkerError> {
        let module = self.get_or_compile(wasm, limits)?;
        self.worker.execute(&module, input, limits)
    }

    /// Returns the total number of fresh module compilations performed by this cache.
    #[must_use]
    pub fn compilation_count(&self) -> u64 {
        self.compilation_count.load(Ordering::Relaxed)
    }
}

/// Pool of [`WasmModuleCache`] instances keyed by `max_wasm_stack_bytes` so dynamic
/// configuration reloads reuse already-compiled modules whenever stack limits match.
pub struct WasmModuleCachePool {
    max_entries_per_stack: usize,
    caches: RwLock<BTreeMap<usize, Arc<WasmModuleCache>>>,
}

impl WasmModuleCachePool {
    /// Creates a new cache pool.
    ///
    /// # Errors
    ///
    /// Returns [`WasmWorkerError`] when `max_entries_per_stack == 0`.
    pub fn new(max_entries_per_stack: usize) -> Result<Self, WasmWorkerError> {
        positive(max_entries_per_stack, "max_entries_per_stack")?;
        Ok(Self {
            max_entries_per_stack,
            caches: RwLock::new(BTreeMap::new()),
        })
    }

    /// Executes `wasm` using the cached engine/module matching `config.max_wasm_stack_bytes`.
    ///
    /// # Errors
    ///
    /// Returns [`WasmWorkerError`] on configuration, compilation, or runtime failures.
    pub fn execute(
        &self,
        config: &WasmWorkerConfig,
        wasm: &[u8],
        input: &[u8],
        limits: &WasmExecutionLimits,
    ) -> Result<Vec<u8>, WasmWorkerError> {
        config.validate()?;
        let cache = self.cache_for(config)?;
        cache.execute_bytes(wasm, input, limits)
    }

    fn cache_for(&self, config: &WasmWorkerConfig) -> Result<Arc<WasmModuleCache>, WasmWorkerError> {
        if let Some(existing) = self
            .caches
            .read()
            .map_err(|_| WasmWorkerError::RuntimeConfiguration)?
            .get(&config.max_wasm_stack_bytes)
            .cloned()
        {
            return Ok(existing);
        }
        let created = Arc::new(WasmModuleCache::new(config, self.max_entries_per_stack)?);
        let mut guard = self
            .caches
            .write()
            .map_err(|_| WasmWorkerError::RuntimeConfiguration)?;
        let entry = guard
            .entry(config.max_wasm_stack_bytes)
            .or_insert_with(|| Arc::clone(&created));
        Ok(Arc::clone(entry))
    }
}

fn guest_range(
    offset: i32,
    length: i32,
    available: usize,
) -> Result<Range<usize>, WasmWorkerError> {
    let start = usize::try_from(offset).map_err(|_| WasmWorkerError::InvalidGuestMemoryRange)?;
    let length = usize::try_from(length).map_err(|_| WasmWorkerError::InvalidGuestMemoryRange)?;
    let end = start
        .checked_add(length)
        .filter(|end| *end <= available)
        .ok_or(WasmWorkerError::InvalidGuestMemoryRange)?;
    Ok(start..end)
}

#[derive(Debug)]
struct ExecutionState {
    memory_bytes: usize,
    table_elements: usize,
    instances: usize,
    tables: usize,
    memories: usize,
}

impl ExecutionState {
    const fn new(limits: &WasmExecutionLimits) -> Self {
        Self {
            memory_bytes: limits.max_memory_bytes,
            table_elements: limits.max_table_elements,
            instances: limits.max_instances,
            tables: limits.max_tables,
            memories: limits.max_memories,
        }
    }
}

impl ResourceLimiter for ExecutionState {
    fn memory_growing(
        &mut self,
        _current: usize,
        desired: usize,
        maximum: Option<usize>,
    ) -> anyhow::Result<bool> {
        if desired > self.memory_bytes {
            return Err(ResourceLimitTrap::Memory.into());
        }
        Ok(maximum.is_none_or(|maximum| desired <= maximum))
    }

    fn memory_grow_failed(&mut self, _error: Error) -> anyhow::Result<()> {
        Err(ResourceLimitTrap::Memory.into())
    }

    fn table_growing(
        &mut self,
        _current: usize,
        desired: usize,
        maximum: Option<usize>,
    ) -> anyhow::Result<bool> {
        if desired > self.table_elements {
            return Err(ResourceLimitTrap::Table.into());
        }
        Ok(maximum.is_none_or(|maximum| desired <= maximum))
    }

    fn table_grow_failed(&mut self, _error: Error) -> anyhow::Result<()> {
        Err(ResourceLimitTrap::Table.into())
    }

    fn instances(&self) -> usize {
        self.instances
    }

    fn tables(&self) -> usize {
        self.tables
    }

    fn memories(&self) -> usize {
        self.memories
    }
}

#[derive(Debug, Error)]
enum ResourceLimitTrap {
    #[error("guest linear memory quota exceeded")]
    Memory,
    #[error("guest table quota exceeded")]
    Table,
}

fn classify_execution_error(error: &Error) -> WasmWorkerError {
    if let Some(limit) = error.downcast_ref::<ResourceLimitTrap>() {
        return match limit {
            ResourceLimitTrap::Memory => WasmWorkerError::MemoryLimitExceeded,
            ResourceLimitTrap::Table => WasmWorkerError::TableLimitExceeded,
        };
    }
    if error.downcast_ref::<Trap>() == Some(&Trap::OutOfFuel) {
        WasmWorkerError::FuelExhausted
    } else {
        WasmWorkerError::GuestTrap
    }
}

fn classify_instantiation_error(error: &Error) -> WasmWorkerError {
    match classify_execution_error(error) {
        WasmWorkerError::MemoryLimitExceeded => WasmWorkerError::MemoryLimitExceeded,
        WasmWorkerError::TableLimitExceeded => WasmWorkerError::TableLimitExceeded,
        WasmWorkerError::FuelExhausted => WasmWorkerError::FuelExhausted,
        _ => WasmWorkerError::InstantiationFailed,
    }
}

#[derive(Debug, Error, Clone, Eq, PartialEq)]
pub enum WasmWorkerError {
    #[error(transparent)]
    Configuration(#[from] WasmConfigError),
    #[error("WASM runtime configuration was rejected")]
    RuntimeConfiguration,
    #[error("WASM module size {actual} exceeds configured limit {configured_limit}")]
    ModuleTooLarge {
        actual: usize,
        configured_limit: usize,
    },
    #[error("WASM input size {actual} exceeds configured limit {configured_limit}")]
    InputTooLarge {
        actual: usize,
        configured_limit: usize,
    },
    #[error("WASM output size {actual} exceeds configured limit {configured_limit}")]
    OutputTooLarge {
        actual: usize,
        configured_limit: usize,
    },
    #[error("WASM module is malformed or uses unsupported features")]
    InvalidModule,
    #[error("WASM module could not be instantiated without host capabilities")]
    InstantiationFailed,
    #[error("WASM module is missing or has an invalid required export {0}")]
    MissingOrInvalidExport(&'static str),
    #[error("WASM module uses unsupported BPMP ABI version {0}")]
    UnsupportedAbiVersion(i32),
    #[error("WASM execution exhausted its configured CPU fuel")]
    FuelExhausted,
    #[error("WASM execution exceeded its configured linear memory quota")]
    MemoryLimitExceeded,
    #[error("WASM execution exceeded its configured table quota")]
    TableLimitExceeded,
    #[error("WASM guest trapped during execution")]
    GuestTrap,
    #[error("WASM guest returned an invalid linear-memory range")]
    InvalidGuestMemoryRange,
}

#[cfg(test)]
mod tests {
    use proptest::collection::vec;
    use proptest::prelude::*;
    use proptest::test_runner::{Config as ProptestConfig, TestRunner};

    use super::*;

    const ECHO_MODULE: &str = r#"
        (module
          (memory (export "memory") 1 8)
          (global $heap (mut i32) (i32.const 1024))
          (func (export "bpmp_abi_version") (result i32) i32.const 1)
          (func (export "bpmp_alloc") (param $len i32) (result i32)
            (local $offset i32)
            global.get $heap
            local.tee $offset
            local.get $len
            i32.add
            global.set $heap
            local.get $offset)
          (func (export "bpmp_run") (param $ptr i32) (param $len i32) (result i32 i32)
            local.get $ptr
            local.get $len))
    "#;

    fn worker() -> WasmtimeWorker {
        WasmtimeWorker::new(&WasmWorkerConfig {
            max_wasm_stack_bytes: 512 * 1024,
        })
        .unwrap()
    }

    fn limits() -> WasmExecutionLimits {
        WasmExecutionLimits {
            max_module_bytes: 64 * 1024,
            max_input_bytes: 32 * 1024,
            max_output_bytes: 32 * 1024,
            max_memory_bytes: 2 * 64 * 1024,
            max_table_elements: 1024,
            max_instances: 1,
            max_tables: 1,
            max_memories: 1,
            fuel: 100_000,
        }
    }

    fn compile(worker: &WasmtimeWorker, source: &str) -> CompiledWasmModule {
        worker
            .compile(&wat::parse_str(source).unwrap(), &limits())
            .unwrap()
    }

    #[test]
    fn host_guest_round_trip_is_equivalent_for_bounded_payloads() {
        // Feature: rust-bpm-platform, Property 45: host-guest data round-trip
        let worker = worker();
        let module = compile(&worker, ECHO_MODULE);
        let mut runner = TestRunner::new(ProptestConfig::with_cases(100));

        runner
            .run(&vec(any::<u8>(), 0..4096), |payload| {
                let output = worker.execute(&module, &payload, &limits()).unwrap();
                prop_assert_eq!(output, payload);
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn sandbox_failures_are_typed_and_do_not_poison_the_host() {
        // Feature: rust-bpm-platform, Property 15: sandbox failures never crash or poison the host
        let worker = worker();
        let echo = compile(&worker, ECHO_MODULE);
        let infinite = compile(
            &worker,
            r#"
                (module
                  (memory (export "memory") 1)
                  (func (export "bpmp_abi_version") (result i32) i32.const 1)
                  (func (export "bpmp_alloc") (param i32) (result i32) i32.const 0)
                  (func (export "bpmp_run") (param i32 i32) (result i32 i32)
                    (loop $forever br $forever)
                    unreachable))
            "#,
        );
        let trap = compile(
            &worker,
            r#"
                (module
                  (memory (export "memory") 1)
                  (func (export "bpmp_abi_version") (result i32) i32.const 1)
                  (func (export "bpmp_alloc") (param i32) (result i32) i32.const 0)
                  (func (export "bpmp_run") (param i32 i32) (result i32 i32)
                    unreachable))
            "#,
        );
        let memory = compile(
            &worker,
            r#"
                (module
                  (memory (export "memory") 1 8)
                  (func (export "bpmp_abi_version") (result i32) i32.const 1)
                  (func (export "bpmp_alloc") (param i32) (result i32)
                    i32.const 2 memory.grow drop i32.const 0)
                  (func (export "bpmp_run") (param $ptr i32) (param $len i32) (result i32 i32)
                    local.get $ptr local.get $len))
            "#,
        );
        let mut runner = TestRunner::new(ProptestConfig::with_cases(100));
        runner
            .run(
                &(0_u8..3, vec(any::<u8>(), 0..512)),
                |(scenario, payload)| {
                    let mut constrained = limits();
                    let result = match scenario {
                        0 => {
                            constrained.fuel = 1_000;
                            worker.execute(&infinite, &payload, &constrained)
                        }
                        1 => worker.execute(&trap, &payload, &constrained),
                        _ => {
                            constrained.max_memory_bytes = 64 * 1024;
                            worker.execute(&memory, &payload, &constrained)
                        }
                    };
                    let expected = match scenario {
                        0 => WasmWorkerError::FuelExhausted,
                        1 => WasmWorkerError::GuestTrap,
                        _ => WasmWorkerError::MemoryLimitExceeded,
                    };
                    prop_assert_eq!(result, Err(expected));
                    prop_assert_eq!(worker.execute(&echo, &payload, &limits()).unwrap(), payload);
                    Ok(())
                },
            )
            .unwrap();
    }

    #[test]
    fn infinite_loop_exhausts_fuel_without_panicking_host() {
        let worker = worker();
        let module = compile(
            &worker,
            r#"
                (module
                  (memory (export "memory") 1)
                  (func (export "bpmp_abi_version") (result i32) i32.const 1)
                  (func (export "bpmp_alloc") (param i32) (result i32) i32.const 0)
                  (func (export "bpmp_run") (param i32 i32) (result i32 i32)
                    (loop $forever br $forever)
                    unreachable))
            "#,
        );
        let mut constrained = limits();
        constrained.fuel = 1_000;

        assert_eq!(
            worker.execute(&module, b"input", &constrained),
            Err(WasmWorkerError::FuelExhausted)
        );
    }

    #[test]
    fn memory_growth_beyond_quota_returns_resource_error() {
        let worker = worker();
        let module = compile(
            &worker,
            r#"
                (module
                  (memory (export "memory") 1 8)
                  (func (export "bpmp_abi_version") (result i32) i32.const 1)
                  (func (export "bpmp_alloc") (param i32) (result i32)
                    i32.const 2
                    memory.grow
                    drop
                    i32.const 0)
                  (func (export "bpmp_run") (param $ptr i32) (param $len i32) (result i32 i32)
                    local.get $ptr local.get $len))
            "#,
        );
        let mut constrained = limits();
        constrained.max_memory_bytes = 64 * 1024;

        assert_eq!(
            worker.execute(&module, b"input", &constrained),
            Err(WasmWorkerError::MemoryLimitExceeded)
        );
    }

    #[test]
    fn guest_panic_is_isolated_as_safe_typed_error() {
        let worker = worker();
        let module = compile(
            &worker,
            r#"
                (module
                  (memory (export "memory") 1)
                  (func (export "bpmp_abi_version") (result i32) i32.const 1)
                  (func (export "bpmp_alloc") (param i32) (result i32) i32.const 0)
                  (func (export "bpmp_run") (param i32 i32) (result i32 i32)
                    unreachable))
            "#,
        );

        assert_eq!(
            worker.execute(&module, b"input", &limits()),
            Err(WasmWorkerError::GuestTrap)
        );
    }

    #[test]
    fn module_and_payload_bounds_fail_before_unsafe_allocation() {
        let worker = worker();
        let wasm = wat::parse_str(ECHO_MODULE).unwrap();
        let mut module_limited = limits();
        module_limited.max_module_bytes = wasm.len() - 1;
        assert!(matches!(
            worker.compile(&wasm, &module_limited),
            Err(WasmWorkerError::ModuleTooLarge { .. })
        ));

        let module = worker.compile(&wasm, &limits()).unwrap();
        let mut input_limited = limits();
        input_limited.max_input_bytes = 2;
        assert!(matches!(
            worker.execute(&module, b"abc", &input_limited),
            Err(WasmWorkerError::InputTooLarge { .. })
        ));

        let mut output_limited = limits();
        output_limited.max_output_bytes = 2;
        assert!(matches!(
            worker.execute(&module, b"abc", &output_limited),
            Err(WasmWorkerError::OutputTooLarge { .. })
        ));
    }

    #[test]
    fn unsupported_abi_version_is_rejected_before_payload_transfer() {
        let worker = worker();
        let module = compile(
            &worker,
            &ECHO_MODULE.replace("(result i32) i32.const 1", "(result i32) i32.const 2"),
        );

        assert_eq!(
            worker.execute(&module, b"input", &limits()),
            Err(WasmWorkerError::UnsupportedAbiVersion(2))
        );
    }

    #[test]
    fn module_cannot_acquire_unconfigured_host_capabilities() {
        let worker = worker();
        let module = compile(
            &worker,
            r#"
                (module
                  (import "wasi_snapshot_preview1" "fd_write" (func $fd_write))
                  (memory (export "memory") 1)
                  (func (export "bpmp_abi_version") (result i32) i32.const 1)
                  (func (export "bpmp_alloc") (param i32) (result i32) i32.const 0)
                  (func (export "bpmp_run") (param $ptr i32) (param $len i32) (result i32 i32)
                    local.get $ptr local.get $len))
            "#,
        );

        assert_eq!(
            worker.execute(&module, b"input", &limits()),
            Err(WasmWorkerError::InstantiationFailed)
        );
    }

    #[test]
    fn module_cache_compiles_once_and_reuses_across_concurrent_executions() {
        let config = WasmWorkerConfig {
            max_wasm_stack_bytes: 512 * 1024,
        };
        let cache = Arc::new(WasmModuleCache::new(&config, 8).unwrap());
        let wasm = Arc::new(wat::parse_str(ECHO_MODULE).unwrap());

        let handles = (0_u32..8)
            .map(|idx| {
                let cache = Arc::clone(&cache);
                let wasm = Arc::clone(&wasm);
                std::thread::spawn(move || {
                    let payload = format!("payload-{idx}").into_bytes();
                    let out = cache.execute_bytes(&wasm, &payload, &limits()).unwrap();
                    assert_eq!(out, payload);
                })
            })
            .collect::<Vec<_>>();
        for handle in handles {
            handle.join().unwrap();
        }
        assert_eq!(cache.compilation_count(), 1);

        let pool = WasmModuleCachePool::new(4).unwrap();
        let out = pool.execute(&config, &wasm, b"pooled", &limits()).unwrap();
        assert_eq!(out, b"pooled");
    }
}
