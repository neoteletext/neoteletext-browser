//! The scripts of the open page, for the developer console's Source tab
//! (REQ-8165): each with where it came from, its size, its address, and
//! its text with its lines numbered as the script host numbers them.

use protocol::rules::PageSub;

use super::{Script, Scripts};
use crate::view_source::{SourceWriter, escaped, numbered};

impl Scripts {
    /// Writes the scripts `page` runs: the channel's, and the page's own,
    /// each read-only as the script host was given it. A script named and
    /// not yet received says so.
    pub fn write_source(&self, page: PageSub, out: &mut SourceWriter) {
        // The scripts are keyed by the page and sub-code the decoder
        // opened; the page's own key when it is the one open.
        let key = self.open.filter(|open| open.page == page.page).unwrap_or(page);
        if let Some(script) = &self.channel_script {
            self.write_script(script, "the channel script channel.ttx names", out);
        }
        match self.pages.get(&key) {
            Some(script) => {
                let origin = if self.named.get(&key) == Some(&script.name) {
                    "the page's script, named by the page file's own line (JS or SCRIPT_REF)"
                } else {
                    "the page's script, named by channel.ttx's page scripts"
                };
                self.write_script(script, origin, out);
            }
            None => {
                if let Some(name) = self.named.get(&key).or_else(|| self.wanted.get(&key)) {
                    out.heading(&format!("Script {}", escaped(name)));
                    out.note("Named for this page and not received");
                }
            }
        }
    }

    fn write_script(&self, script: &Script, origin: &str, out: &mut SourceWriter) {
        out.heading(&format!("Script {}", escaped(&script.name)));
        out.text(&format!("From {origin}"));
        out.text(&format!("Address {}", escaped(&format!("{}{}", self.facts.channel_url, script.name))));
        out.text(&format!("{} bytes", script.source.len()));
        out.heading("Lines numbered as the Log tab's errors number them");
        numbered(&String::from_utf8_lossy(&script.source), out);
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing, reason = "a test")]

    use super::*;

    /// REQ-8165: the channel's script and the page's own are each shown
    /// with their origin, size, address and numbered lines; a script a
    /// page file names that has not arrived is noted.
    #[test]
    fn each_script_is_shown_with_its_origin() {
        let mut scripts = Scripts::new();
        scripts.facts.channel_url = "https://example.test/news/".into();
        scripts.channel_script = Some(Script { name: "channel.js".into(), source: b"let a = 1;\nthrow a;".to_vec() });
        let page = PageSub::new(0x100, 0);
        scripts.pages.insert(page, Script { name: "quiz.js".into(), source: b"x\r\ny".to_vec() });
        scripts.named.insert(page, "quiz.js".into());
        let mut out = SourceWriter::new();
        scripts.write_source(page, &mut out);
        let texts: Vec<&str> = out.lines().iter().map(|line| line.text.as_str()).collect();
        let expected = [
            "Script channel.js",
            "From the channel script channel.ttx names",
            "Address https://example.test/news/channel.js",
            "19 bytes",
            "Lines numbered as the Log tab's errors number them",
            "1  let a = 1;",
            "2  throw a;",
            "Script quiz.js",
            "From the page's script, named by the page file's own line (JS or SCRIPT_REF)",
            "Address https://example.test/news/quiz.js",
            "4 bytes",
            "Lines numbered as the Log tab's errors number them",
            "1  x",
            "2  y",
        ];
        assert_eq!(texts, expected);

        scripts.named.insert(page, "other.js".into());
        let mut out = SourceWriter::new();
        scripts.write_source(page, &mut out);
        assert!(out.lines().iter().any(|line| line.text == "From the page's script, named by channel.ttx's page scripts"));

        scripts.pages.clear();
        let mut out = SourceWriter::new();
        scripts.write_source(page, &mut out);
        assert!(out.lines().iter().any(|line| line.text == "Script other.js"));
        assert!(out.lines().iter().any(|line| line.text == "Named for this page and not received"));
    }
}
