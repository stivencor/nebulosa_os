//! Console output trait (NBL-37): the kernel consumes `&mut dyn ConsoleOut`
//! without knowing which arch driver sits behind it. The `ConsoleWriter`
//! adapter lets any `ConsoleOut` be used with `write!`/`writeln!`.

pub trait ConsoleOut {
    fn write_str(&mut self, s: &str);
}

/// Adapter over a `dyn ConsoleOut` implementing `core::fmt::Write`.
pub struct ConsoleWriter<'a>(pub &'a mut dyn ConsoleOut);

impl core::fmt::Write for ConsoleWriter<'_> {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        self.0.write_str(s);
        Ok(())
    }
}
