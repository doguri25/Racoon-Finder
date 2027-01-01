//! Stands in for the crate of this name on crates.io, which runs WebAssembly, for `typst-library`: the only
//! one that asks for it.
//!
//! Typst runs plugins with it that a document names. The documents that rf-convert has Typst set are written
//! by `office2pdf` and name none, and what is not there can not run what a crafted file brings. No module
//! loads here ([`Module::new`] fails), so none of what comes after a module can exist: those types have no
//! value ([`Never`]), and their functions need no code.

use std::fmt;
use std::marker::PhantomData;

/// Has no value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Never {}

/// Why no module loads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Error;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("this program runs no WebAssembly")
    }
}

impl std::error::Error for Error {}

#[derive(Clone, Copy, Debug, Default)]
pub struct Config;

impl Config {
    pub fn wasm_relaxed_simd(&mut self, _enable: bool) -> &mut Self {
        self
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Engine;

impl Engine {
    pub fn new(_config: &Config) -> Self {
        Self
    }
}

#[derive(Clone, Debug)]
pub struct Module(Never);

impl Module {
    /// # Errors
    ///
    /// Always: see the top of this file.
    pub fn new(_engine: &Engine, _wasm: &[u8]) -> Result<Self, Error> {
        Err(Error)
    }

    pub fn get_export(&self, _name: &str) -> Option<ExternType> {
        match self.0 {}
    }

    pub fn exports(&self) -> std::vec::IntoIter<ExportType> {
        match self.0 {}
    }
}

#[derive(Clone, Debug)]
pub struct ExportType(Never);

impl ExportType {
    pub fn name(&self) -> &str {
        match self.0 {}
    }

    pub fn ty(&self) -> &ExternType {
        match self.0 {}
    }
}

#[derive(Clone, Debug)]
pub enum ExternType {
    Func(FuncType),
    Memory(MemoryType),
}

#[derive(Clone, Debug)]
pub struct MemoryType(Never);

#[derive(Clone, Debug)]
pub struct FuncType(Never);

impl FuncType {
    pub fn params(&self) -> &[ValType] {
        match self.0 {}
    }

    pub fn results(&self) -> &[ValType] {
        match self.0 {}
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ValType {
    I32,
}

#[derive(Clone, Debug)]
#[non_exhaustive]
pub enum Val {
    I32(i32),
}

#[derive(Debug)]
pub struct Linker<T> {
    engine: Engine,
    data: PhantomData<fn(T)>,
}

impl<T> Linker<T> {
    pub fn new(engine: &Engine) -> Self {
        Self {
            engine: *engine,
            data: PhantomData,
        }
    }

    pub fn engine(&self) -> &Engine {
        &self.engine
    }

    /// # Errors
    ///
    /// Never: nothing will call the function.
    pub fn func_wrap<F>(
        &mut self,
        _module: &str,
        _name: &str,
        _func: F,
    ) -> Result<&mut Self, Error> {
        Ok(self)
    }

    /// # Errors
    ///
    /// Never: there is no module.
    pub fn instantiate_and_start(
        &self,
        _store: &mut Store<T>,
        module: &Module,
    ) -> Result<Instance, Error> {
        match module.0 {}
    }
}

#[derive(Debug)]
pub struct Store<T>(T);

impl<T> Store<T> {
    pub fn new(_engine: &Engine, data: T) -> Self {
        Self(data)
    }

    pub fn data_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Instance(Never);

impl Instance {
    pub fn get_export<S>(&self, _store: &S, _name: &str) -> Option<Extern> {
        match self.0 {}
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Extern(Never);

impl Extern {
    pub fn into_func(self) -> Option<Func> {
        match self.0 {}
    }

    pub fn into_memory(self) -> Option<Memory> {
        match self.0 {}
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Func(Never);

impl Func {
    pub fn ty<S>(&self, _store: &S) -> FuncType {
        match self.0 {}
    }

    /// # Errors
    ///
    /// Never: there is no function.
    pub fn call<S>(
        &self,
        _store: &mut S,
        _inputs: &[Val],
        _outputs: &mut [Val],
    ) -> Result<(), Error> {
        match self.0 {}
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Memory(Never);

impl Memory {
    pub fn size<S>(&self, _store: &S) -> u64 {
        match self.0 {}
    }

    pub fn data<'a, S>(&self, _store: &'a S) -> &'a [u8] {
        match self.0 {}
    }

    pub fn data_mut<'a, S>(&self, _store: &'a mut S) -> &'a mut [u8] {
        match self.0 {}
    }

    /// # Errors
    ///
    /// Never: there is no memory.
    pub fn grow<S>(&self, _store: &mut S, _pages: u64) -> Result<u64, Error> {
        match self.0 {}
    }

    /// # Errors
    ///
    /// Never: there is no memory.
    pub fn read<S>(&self, _store: &S, _offset: usize, _buffer: &mut [u8]) -> Result<(), Error> {
        match self.0 {}
    }

    /// # Errors
    ///
    /// Never: there is no memory.
    pub fn write<S>(&self, _store: &mut S, _offset: usize, _buffer: &[u8]) -> Result<(), Error> {
        match self.0 {}
    }
}

#[derive(Debug)]
pub struct Caller<'a, T> {
    never: Never,
    data: PhantomData<&'a mut T>,
}

impl<T> Caller<'_, T> {
    pub fn get_export(&self, _name: &str) -> Option<Extern> {
        match self.never {}
    }

    pub fn data_mut(&mut self) -> &mut T {
        match self.never {}
    }
}

#[cfg(test)]
mod tests {
    use super::{Config, Engine, Module};

    #[test]
    fn nothing_loads() {
        // The smallest module there is.
        let empty = b"\0asm\x01\0\0\0";
        assert!(Module::new(&Engine::new(&Config), empty).is_err());
    }
}
