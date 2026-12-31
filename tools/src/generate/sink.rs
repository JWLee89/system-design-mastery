//! Row sink: formats rows as csv / tsv / ndjson / sql straight into a byte buffer (no per-row
//! allocation), and flushes to stdout or a file. Memory use is constant (a ~256 KiB buffer).

use super::args::fmt_ts;
use std::io::{self, Write};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Format {
    Csv,
    Tsv,
    Ndjson,
    Sql,
}

impl Format {
    pub fn parse(s: &str) -> Result<Format, String> {
        match s {
            "csv" => Ok(Format::Csv),
            "tsv" => Ok(Format::Tsv),
            "ndjson" | "json" => Ok(Format::Ndjson),
            "sql" => Ok(Format::Sql),
            _ => Err(format!("usage: --format must be csv|ndjson|sql|tsv, got '{s}'")),
        }
    }
}

const FLUSH_AT: usize = 256 * 1024;
pub const SQL_BATCH: u64 = 1000;

pub struct Sink {
    fmt: Format,
    cols: &'static [&'static str],
    table: String,
    pub buf: Vec<u8>,
    out: Box<dyn Write>,
    col: usize,
    rows_in_stmt: u64,
    pub rows: u64,
    err: Option<io::Error>,
}

impl Sink {
    pub fn new(fmt: Format, cols: &'static [&'static str], table: String, out: Box<dyn Write>) -> Sink {
        Sink { fmt, cols, table, buf: Vec::with_capacity(FLUSH_AT + 4096), out, col: 0, rows_in_stmt: 0, rows: 0, err: None }
    }

    pub fn header(&mut self) {
        let sep = if self.fmt == Format::Tsv { '\t' } else { ',' };
        let line = self.cols.join(&sep.to_string());
        self.buf.extend_from_slice(line.as_bytes());
        self.buf.push(b'\n');
    }

    #[inline]
    pub fn row_start(&mut self) {
        self.col = 0;
        match self.fmt {
            Format::Ndjson => self.buf.push(b'{'),
            Format::Sql => {
                if self.rows_in_stmt == 0 {
                    self.buf.extend_from_slice(b"INSERT INTO ");
                    self.buf.extend_from_slice(self.table.as_bytes());
                    self.buf.extend_from_slice(b" (");
                    self.buf.extend_from_slice(self.cols.join(", ").as_bytes());
                    self.buf.extend_from_slice(b") VALUES\n(");
                } else {
                    self.buf.extend_from_slice(b",\n(");
                }
            }
            _ => {}
        }
    }

    #[inline]
    fn field_start(&mut self) {
        if self.col > 0 {
            self.buf.push(if self.fmt == Format::Tsv { b'\t' } else { b',' });
            if self.fmt == Format::Sql {
                self.buf.push(b' ');
            }
        }
        if self.fmt == Format::Ndjson {
            self.buf.push(b'"');
            self.buf.extend_from_slice(self.cols[self.col].as_bytes());
            self.buf.extend_from_slice(b"\":");
        }
        self.col += 1;
    }

    #[inline]
    pub fn row_end(&mut self) {
        debug_assert_eq!(self.col, self.cols.len(), "column count mismatch");
        self.rows += 1;
        match self.fmt {
            Format::Ndjson => self.buf.extend_from_slice(b"}\n"),
            Format::Sql => {
                self.buf.push(b')');
                self.rows_in_stmt += 1;
                if self.rows_in_stmt == SQL_BATCH {
                    self.buf.extend_from_slice(b";\n");
                    self.rows_in_stmt = 0;
                }
            }
            _ => self.buf.push(b'\n'),
        }
        if self.buf.len() >= FLUSH_AT {
            self.flush_buf();
        }
    }

    pub fn int(&mut self, v: i64) {
        self.field_start();
        push_int(&mut self.buf, v);
    }

    pub fn uint(&mut self, v: u64) {
        self.field_start();
        push_uint(&mut self.buf, v);
    }

    /// Pre-formatted numeric literal (e.g. "12.345").
    pub fn num(&mut self, text: &str) {
        self.field_start();
        self.buf.extend_from_slice(text.as_bytes());
    }

    pub fn fixed3(&mut self, v: f64) {
        self.field_start();
        let neg = v < 0.0;
        let m = (v.abs() * 1000.0).round() as u64;
        if neg && m != 0 {
            self.buf.push(b'-');
        }
        push_uint(&mut self.buf, m / 1000);
        self.buf.push(b'.');
        let f = m % 1000;
        self.buf.extend_from_slice(&[b'0' + (f / 100) as u8, b'0' + ((f / 10) % 10) as u8, b'0' + (f % 10) as u8]);
    }

    pub fn bool(&mut self, v: bool) {
        self.field_start();
        self.buf.extend_from_slice(if v { b"true" } else { b"false" });
    }

    pub fn null(&mut self) {
        self.field_start();
        self.buf.extend_from_slice(match self.fmt {
            Format::Csv => b"",
            Format::Tsv => b"\\N",
            Format::Ndjson => b"null",
            Format::Sql => b"NULL",
        });
    }

    /// Timestamp: epoch seconds, ISO-8601 UTC.
    pub fn ts(&mut self, epoch_s: i64) {
        self.ts_ms_inner(epoch_s * 1000, false);
    }

    /// Timestamp with millisecond precision.
    pub fn ts_ms(&mut self, epoch_ms: i64) {
        self.ts_ms_inner(epoch_ms, true);
    }

    fn ts_ms_inner(&mut self, ms: i64, with_ms: bool) {
        let mut b = [0u8; 24];
        let n = fmt_ts(ms, with_ms, &mut b);
        self.field_start();
        let quote = matches!(self.fmt, Format::Ndjson | Format::Sql);
        if quote {
            self.buf.push(if self.fmt == Format::Sql { b'\'' } else { b'"' });
        }
        self.buf.extend_from_slice(&b[..n]);
        if quote {
            self.buf.push(if self.fmt == Format::Sql { b'\'' } else { b'"' });
        }
    }

    pub fn str(&mut self, s: &str) {
        self.field_start();
        let b = s.as_bytes();
        match self.fmt {
            Format::Csv => {
                if b.iter().any(|&c| matches!(c, b',' | b'"' | b'\n' | b'\r')) || b.is_empty() {
                    // empty string is quoted so it is distinguishable from NULL (empty unquoted)
                    self.buf.push(b'"');
                    for &c in b {
                        if c == b'"' {
                            self.buf.push(b'"');
                        }
                        self.buf.push(c);
                    }
                    self.buf.push(b'"');
                } else {
                    self.buf.extend_from_slice(b);
                }
            }
            Format::Tsv => {
                for &c in b {
                    match c {
                        b'\t' => self.buf.extend_from_slice(b"\\t"),
                        b'\n' => self.buf.extend_from_slice(b"\\n"),
                        b'\r' => self.buf.extend_from_slice(b"\\r"),
                        b'\\' => self.buf.extend_from_slice(b"\\\\"),
                        _ => self.buf.push(c),
                    }
                }
            }
            Format::Ndjson => {
                self.buf.push(b'"');
                for &c in b {
                    match c {
                        b'"' => self.buf.extend_from_slice(b"\\\""),
                        b'\\' => self.buf.extend_from_slice(b"\\\\"),
                        b'\n' => self.buf.extend_from_slice(b"\\n"),
                        b'\r' => self.buf.extend_from_slice(b"\\r"),
                        b'\t' => self.buf.extend_from_slice(b"\\t"),
                        0..=0x1f => self.buf.extend_from_slice(format!("\\u{:04x}", c).as_bytes()),
                        _ => self.buf.push(c),
                    }
                }
                self.buf.push(b'"');
            }
            Format::Sql => {
                self.buf.push(b'\'');
                for &c in b {
                    if c == b'\'' {
                        self.buf.push(b'\'');
                    }
                    self.buf.push(c);
                }
                self.buf.push(b'\'');
            }
        }
    }

    fn flush_buf(&mut self) {
        if self.err.is_none() {
            if let Err(e) = self.out.write_all(&self.buf) {
                self.err = Some(e);
            }
        }
        self.buf.clear();
    }

    /// True once the downstream closed or a write failed: generators should stop early.
    pub fn failed(&self) -> bool {
        self.err.is_some()
    }

    pub fn finish(mut self) -> Result<u64, String> {
        if self.fmt == Format::Sql && self.rows_in_stmt > 0 {
            self.buf.extend_from_slice(b";\n");
        }
        self.flush_buf();
        if self.err.is_none() {
            if let Err(e) = self.out.flush() {
                self.err = Some(e);
            }
        }
        match self.err {
            // `sdm gen ... | head` is normal usage, not an error.
            Some(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(self.rows),
            Some(e) => Err(format!("write failed: {e}")),
            None => Ok(self.rows),
        }
    }
}

#[inline]
pub fn push_uint(buf: &mut Vec<u8>, mut v: u64) {
    let mut tmp = [0u8; 20];
    let mut i = 20;
    loop {
        i -= 1;
        tmp[i] = b'0' + (v % 10) as u8;
        v /= 10;
        if v == 0 {
            break;
        }
    }
    buf.extend_from_slice(&tmp[i..]);
}

#[inline]
pub fn push_int(buf: &mut Vec<u8>, v: i64) {
    if v < 0 {
        buf.push(b'-');
    }
    push_uint(buf, v.unsigned_abs());
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    struct Shared(Arc<Mutex<Vec<u8>>>);
    impl Write for Shared {
        fn write(&mut self, b: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().extend_from_slice(b);
            Ok(b.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn render(fmt: Format, rows: u64) -> String {
        let store = Arc::new(Mutex::new(Vec::new()));
        let mut s = Sink::new(fmt, &["id", "name", "n", "ts"], "t".into(), Box::new(Shared(store.clone())));
        if matches!(fmt, Format::Csv | Format::Tsv) {
            s.header();
        }
        for i in 0..rows {
            s.row_start();
            s.uint(i);
            s.str("o'b,\"x\"\t\\");
            s.null();
            s.ts(0);
            s.row_end();
        }
        s.finish().unwrap();
        let v = store.lock().unwrap().clone();
        String::from_utf8(v).unwrap()
    }

    #[test]
    fn formats() {
        assert_eq!(render(Format::Csv, 1), "id,name,n,ts\n0,\"o'b,\"\"x\"\"\t\\\",,1970-01-01T00:00:00Z\n");
        assert_eq!(render(Format::Tsv, 1), "id\tname\tn\tts\n0\to'b,\"x\"\\t\\\\\t\\N\t1970-01-01T00:00:00Z\n");
        assert_eq!(render(Format::Ndjson, 1), "{\"id\":0,\"name\":\"o'b,\\\"x\\\"\\t\\\\\",\"n\":null,\"ts\":\"1970-01-01T00:00:00Z\"}\n");
        assert_eq!(
            render(Format::Sql, 2),
            "INSERT INTO t (id, name, n, ts) VALUES\n(0, 'o''b,\"x\"\t\\', NULL, '1970-01-01T00:00:00Z'),\n(1, 'o''b,\"x\"\t\\', NULL, '1970-01-01T00:00:00Z');\n"
        );
    }

    #[test]
    fn sql_batches_of_1000() {
        let s = render(Format::Sql, 2500);
        assert_eq!(s.matches("INSERT INTO").count(), 3);
        assert_eq!(s.matches(";\n").count(), 3);
    }

    #[test]
    fn fixed3_formats() {
        let store = Arc::new(Mutex::new(Vec::new()));
        let mut s = Sink::new(Format::Csv, &["a", "b", "c"], "t".into(), Box::new(Shared(store.clone())));
        s.row_start();
        s.fixed3(12.3456);
        s.fixed3(-0.5);
        s.fixed3(0.0004);
        s.row_end();
        s.finish().unwrap();
        assert_eq!(String::from_utf8(store.lock().unwrap().clone()).unwrap(), "12.346,-0.500,0.000\n");
    }
}
