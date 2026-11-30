//! Which files a click in the file panel opens; any other is only selected.

use serde::{Deserialize, Serialize};

use crate::preview::{image_format, language_for};

/// The `open_files` block of the settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct OpenRules {
    /// Text and code.
    pub text: bool,
    pub images: bool,
    /// Extensions (or whole names) opened as well.
    pub also: Vec<String>,
    /// Extensions (or whole names) never opened by a click.
    pub never: Vec<String>,
}

impl Default for OpenRules {
    fn default() -> Self {
        OpenRules { text: true, images: false, also: Vec::new(), never: Vec::new() }
    }
}

/// Text formats without a highlighter.
const TEXT: &[&str] = &[
    "txt", "text", "log", "csv", "tsv", "ini", "cfg", "conf", "config", "properties", "env", "xml", "xsl", "xsd", "plist", "rst", "adoc", "org", "tex", "bib", "diff", "patch", "rb",
    "php", "pl", "pm", "r", "jl", "kt", "kts", "swift", "scala", "cs", "fs", "ex", "exs", "erl", "hs", "ml", "clj", "dart", "vue", "svelte", "astro", "scss", "sass", "less", "fish",
    "ps1", "bat", "cmd", "graphql", "gql", "proto", "tf", "hcl", "nix", "cmake", "gradle", "lock", "service", "timer", "socket", "desktop", "rules", "vim", "el", "asm", "s", "m", "mm",
    "ipynb", "srt", "vtt", "po", "json5", "jsonl", "ndjson", "editorconfig", "gitignore", "gitattributes", "dockerignore", "tmpl", "j2", "in",
];

/// Text files known by their whole name.
const NAMES: &[&str] = &[
    "readme", "license", "licence", "copying", "authors", "contributors", "changelog", "changes", "news", "notice", "todo", "install", "version", "dockerfile", "containerfile",
    "justfile", "rakefile", "gemfile", "procfile", "vagrantfile", "jenkinsfile", "brewfile", "pkgbuild", "cmakelists.txt", "hosts", "fstab", "passwd", "crontab", ".gitconfig",
    ".vimrc", ".inputrc", ".npmrc", ".tmux.conf", ".zprofile", ".zshenv", ".bash_history", ".zsh_history",
];

fn ext(name: &str) -> Option<&str> {
    name.rsplit_once('.').map(|(_, e)| e).filter(|e| !e.is_empty())
}

pub fn is_text_name(name: &str) -> bool {
    let lower = name.to_lowercase();
    image_format(&lower).is_none() && (language_for(&lower).is_some() || NAMES.contains(&lower.as_str()) || ext(&lower).is_some_and(|e| TEXT.contains(&e)))
}

/// What a list field means: extensions or names, apart by commas or spaces, with or without
/// "*." or "." in front (a name such as ".env" is an extension here too), each once.
pub fn parse_list(s: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for w in s.split([',', ';', ' ', '\n', '\t', '\u{ff0c}', '\u{ff1b}', '\u{3001}']) {
        let w = w.trim().trim_start_matches('*').trim_start_matches('.').to_lowercase();
        if !w.is_empty() && !out.contains(&w) {
            out.push(w);
        }
    }
    out
}

fn listed(list: &[String], name: &str) -> bool {
    let lower = name.to_lowercase();
    list.iter().any(|l| {
        let l = l.to_lowercase();
        let l = l.trim_start_matches('*').trim_start_matches('.');
        !l.is_empty() && (lower == l || lower.strip_suffix(l).is_some_and(|stem| stem.ends_with('.')))
    })
}

impl OpenRules {
    /// Whether a click on a file of this name opens it.
    pub fn opens(&self, name: &str) -> bool {
        if listed(&self.never, name) {
            return false;
        }
        listed(&self.also, name) || (self.text && is_text_name(name)) || (self.images && image_format(name).is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_opens_and_the_rest_is_selected() {
        let r = OpenRules::default();
        for n in ["a.rs", "README", "readme.md", "x.log", "Dockerfile", ".gitignore", ".env", ".env.local", "Makefile", "a.JSON", "nginx.conf", "Cargo.lock", ".zshrc"] {
            assert!(r.opens(n), "{n}");
        }
        for n in ["a.png", "a.svg", "a.zip", "a.tar.gz", "a.pdf", "a.mp4", "program", "a.", "core.1234", "a.so", "a.docx"] {
            assert!(!r.opens(n), "{n}");
        }
    }

    #[test]
    fn the_settings_decide() {
        let r = OpenRules { images: true, also: parse_list("*.pdf, tar.gz  program"), never: parse_list(".log;README"), ..Default::default() };
        assert!(r.opens("a.png") && r.opens("a.PDF") && r.opens("x.tar.gz") && r.opens("program") && r.opens("a.rs"));
        assert!(!r.opens("a.log") && !r.opens("readme") && !r.opens("x.gz") && !r.opens("myprogram"));
        // Never wins.
        assert!(!OpenRules { also: parse_list("log"), never: parse_list("log"), ..Default::default() }.opens("a.log"));
        let none = OpenRules { text: false, ..Default::default() };
        assert!(!none.opens("a.rs"));
        assert_eq!(parse_list("a, .A;*.b、c"), ["a", "b", "c"]);
    }
}
