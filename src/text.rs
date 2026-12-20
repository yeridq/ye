use std::borrow::Cow;

fn plain(bytes: &[u8]) -> bool {
    bytes.iter().fold(true, |plain, &b| {
        plain & (matches!(b, b' '..=b'~') | matches!(b, b'\t' | b'\n'))
    })
}

pub(crate) fn clean_log(bytes: &[u8]) -> Cow<'_, str> {
    if plain(bytes)
        && let Ok(text) = str::from_utf8(bytes)
    {
        return Cow::Borrowed(text);
    }
    Cow::Owned(clean(bytes))
}

pub(crate) fn clean(bytes: &[u8]) -> String {
    let mut s = if bytes.contains(&27) {
        let mut out = Plain(String::with_capacity(bytes.len()));
        let mut parser = vte::Parser::new();
        parser.advance(&mut out, bytes);
        parser.advance(&mut out, &[0]);
        out.0
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    };
    normalize(&mut s);
    s
}

pub(crate) fn clean_owned(text: &mut String) {
    if plain(text.as_bytes()) {
        return;
    }
    if text.as_bytes().contains(&27) {
        *text = clean(text.as_bytes());
    } else {
        normalize(text);
    }
}

fn normalize(s: &mut String) {
    if s.contains('\r') {
        *s = s.replace("\r\n", "\n").replace('\r', "\n")
    }
    s.retain(|c| !c.is_control() || matches!(c, '\n' | '\t'));
}

struct Plain(String);
impl vte::Perform for Plain {
    fn print(&mut self, c: char) {
        self.0.push(c);
    }
    fn execute(&mut self, byte: u8) {
        if matches!(byte, b'\t' | b'\r' | b'\n') {
            self.0.push(byte as char);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_logs_borrow_input_and_other_bytes_keep_cleaning_semantics() {
        let ascii = b"\tbuild: 1 passed, 0 failed\n";
        assert!(matches!(clean_log(ascii), Cow::Borrowed(_)));
        for byte in u8::MIN..=u8::MAX {
            let bytes = [b'a', byte, b'b', b'\n'];
            assert_eq!(clean_log(&bytes), clean(&bytes), "{byte}");
        }
        let mixed = "one\r\ntwo\r\u{1b}[31merror\u{1b}[0m ✓\u{85}\n".as_bytes();
        assert_eq!(clean_log(mixed), "one\ntwo\nerror ✓\n");
    }
}
