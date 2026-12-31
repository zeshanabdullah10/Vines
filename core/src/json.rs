//! A tiny JSON writer. Keeps the WebAssembly build small.

pub struct Json {
    pub out: String,
    comma: bool,
}
impl Default for Json {
    fn default() -> Self {
        Json { out: String::with_capacity(1 << 16), comma: false }
    }
}
impl Json {
    fn sep(&mut self) {
        if self.comma {
            self.out.push(',');
        }
        self.comma = true;
    }
    pub fn open(&mut self, c: char) -> &mut Self {
        self.sep();
        self.out.push(c);
        self.comma = false;
        self
    }
    pub fn close(&mut self, c: char) -> &mut Self {
        self.out.push(c);
        self.comma = true;
        self
    }
    pub fn key(&mut self, k: &str) -> &mut Self {
        self.sep();
        quote(&mut self.out, k);
        self.out.push(':');
        self.comma = false;
        self
    }
    pub fn str(&mut self, s: &str) -> &mut Self {
        self.sep();
        quote(&mut self.out, s);
        self
    }
    pub fn num(&mut self, n: impl Into<i64>) -> &mut Self {
        self.sep();
        self.out.push_str(&n.into().to_string());
        self
    }
    pub fn bool(&mut self, b: bool) -> &mut Self {
        self.sep();
        self.out.push_str(if b { "true" } else { "false" });
        self
    }
    pub fn null(&mut self) -> &mut Self {
        self.sep();
        self.out.push_str("null");
        self
    }
    pub fn kv(&mut self, k: &str, v: &str) -> &mut Self {
        self.key(k).str(v)
    }
    pub fn kn(&mut self, k: &str, v: impl Into<i64>) -> &mut Self {
        self.key(k).num(v)
    }
    pub fn nums<T: Copy + Into<i64>>(&mut self, k: &str, v: &[T]) -> &mut Self {
        self.key(k).open('[');
        for &x in v {
            self.num(x);
        }
        self.close(']')
    }
    pub fn strs<S: AsRef<str>>(&mut self, k: &str, v: &[S]) -> &mut Self {
        self.key(k).open('[');
        for x in v {
            self.str(x.as_ref());
        }
        self.close(']')
    }
}
pub fn quote(o: &mut String, s: &str) {
    o.push('"');
    for c in s.chars() {
        match c {
            '"' => o.push_str("\\\""),
            '\\' => o.push_str("\\\\"),
            '\n' => o.push_str("\\n"),
            '\r' => o.push_str("\\r"),
            '\t' => o.push_str("\\t"),
            // `<` is escaped so the JSON can sit inside a <script> tag.
            '<' => o.push_str("\\u003c"),
            '\u{2028}' => o.push_str("\\u2028"),
            '\u{2029}' => o.push_str("\\u2029"),
            c if (c as u32) < 32 => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o.push('"');
}
