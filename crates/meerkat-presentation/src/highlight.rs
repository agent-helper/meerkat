//! Coarse code coloring for Markdown code blocks: keywords, strings, comments and numbers by
//! language family. Not a parser; it only has to make code scannable at a glance.
use std::ops::Range;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Token {
    Keyword,
    String,
    Comment,
    Number,
    /// A name right before `(`, or a Rust macro before `!(`.
    Function,
    /// A capitalized name that is not all caps.
    Type,
    /// A `+` line of a diff.
    Added,
    /// A `-` line of a diff.
    Removed,
}

/// Byte ranges of `code` to color, in order and without overlap. Unknown languages get none.
pub fn highlight(language: &str, code: &str) -> Vec<(Range<usize>, Token)> {
    match language_of(language) {
        Some(Language::Diff) => diff(code),
        Some(Language::Code(_, syntax)) => scan(syntax, code),
        _ => Vec::new(),
    }
}

/// The file extension for code fenced as `language`; `txt` unless the fence names a known
/// language or is a plain name, so it never steps outside a folder.
pub fn extension(language: &str) -> String {
    match language_of(language) {
        Some(Language::Diff) => "diff".into(),
        Some(Language::Code(extension, _) | Language::Plain(extension)) => extension.into(),
        None => {
            let name = name(language);
            if !name.is_empty()
                && name.len() <= 12
                && name.bytes().all(|b| b.is_ascii_alphanumeric())
            {
                name
            } else {
                "txt".into()
            }
        }
    }
}

/// Fence info like `rust,ignore` or `ts:src/a.ts` names the language first.
fn name(language: &str) -> String {
    language
        .split([',', ':'])
        .next()
        .unwrap_or_default()
        .trim()
        .to_ascii_lowercase()
}

/// How one language family spells comments, strings and keywords.
struct Syntax {
    /// A `#` comment needs whitespace or a line start before it.
    line_comments: &'static [&'static str],
    block_comment: Option<(&'static str, &'static str)>,
    /// Opener, closer, and whether the string may span lines; longest openers first.
    strings: &'static [(&'static str, &'static str, bool)],
    /// `'x'` is a character literal; any other `'` (a Rust lifetime) is plain.
    char_literals: bool,
    /// Markup: the name after `<` or `</` is colored like a keyword.
    tags: bool,
    /// Space-separated.
    keywords: &'static str,
    ignore_case: bool,
    /// Calls color as functions and capitalized names as types.
    names: bool,
}

const C_STRINGS: &[(&str, &str, bool)] = &[("\"", "\"", false)];
const QUOTES: &[(&str, &str, bool)] = &[("\"", "\"", false), ("'", "'", false)];
const TRIPLE_QUOTES: &[(&str, &str, bool)] = &[
    ("\"\"\"", "\"\"\"", true),
    ("'''", "'''", true),
    ("\"", "\"", false),
    ("'", "'", false),
];

const PLAIN: Syntax = Syntax {
    line_comments: &[],
    block_comment: None,
    strings: &[],
    char_literals: false,
    tags: false,
    keywords: "",
    ignore_case: false,
    names: false,
};

const RUST: Syntax = Syntax {
    line_comments: &["//"],
    block_comment: Some(("/*", "*/")),
    strings: &[("\"", "\"", true)],
    char_literals: true,
    keywords: "as async await break const continue crate dyn else enum extern false fn for if impl \
        in let loop match mod move mut pub ref return self Self static struct super trait true \
        type unsafe use where while",
    names: true,
    ..PLAIN
};

const JS: Syntax = Syntax {
    line_comments: &["//"],
    block_comment: Some(("/*", "*/")),
    strings: &[("`", "`", true), ("\"", "\"", false), ("'", "'", false)],
    keywords: "abstract as async await break case catch class const continue debugger declare \
        default delete do else enum export extends false finally for from function if implements \
        import in instanceof interface keyof let new null of private protected public readonly \
        return satisfies static super switch this throw true try type typeof undefined var void \
        while yield",
    names: true,
    ..PLAIN
};

const GO: Syntax = Syntax {
    line_comments: &["//"],
    block_comment: Some(("/*", "*/")),
    strings: &[("`", "`", true), ("\"", "\"", false)],
    char_literals: true,
    keywords: "break case chan const continue default defer else fallthrough false for func go \
        goto if import interface iota map nil package range return select struct switch true type \
        var",
    names: true,
    ..PLAIN
};

const C: Syntax = Syntax {
    line_comments: &["//"],
    block_comment: Some(("/*", "*/")),
    strings: C_STRINGS,
    char_literals: true,
    keywords: "auto bool break case char class const constexpr continue default define delete do \
        double else endif enum extern false float for goto if ifdef ifndef include inline int long \
        namespace new nullptr NULL private protected public register return short signed sizeof \
        static struct switch template this true typedef typename union unsigned using virtual void \
        volatile while",
    names: true,
    ..PLAIN
};

/// Java, Kotlin, Swift, C#, Scala, Dart: one shared list is close enough for all of them.
const JVM: Syntax = Syntax {
    line_comments: &["//"],
    block_comment: Some(("/*", "*/")),
    strings: &[("\"\"\"", "\"\"\"", true), ("\"", "\"", false)],
    char_literals: true,
    keywords: "abstract as async await boolean break byte case catch char class companion const \
        continue data default defer do double else enum extends extension false final finally \
        float for fun func guard if implements import in init int interface internal is lateinit \
        let long namespace new nil null object open override package private protected public \
        readonly return sealed self short static struct super switch this throw throws true try \
        typealias val var void when where while",
    names: true,
    ..PLAIN
};

const PYTHON: Syntax = Syntax {
    line_comments: &["#"],
    strings: TRIPLE_QUOTES,
    keywords: "False None True and as assert async await break case class continue def del elif \
        else except finally for from global if import in is lambda match nonlocal not or pass \
        raise return self try while with yield",
    names: true,
    ..PLAIN
};

const SHELL: Syntax = Syntax {
    line_comments: &["#"],
    strings: QUOTES,
    keywords: "alias break case cd continue declare do done echo elif else esac eval exec exit \
        export fi for function if in local printf read readonly return set shift source sudo then \
        trap unset until while",
    ..PLAIN
};

const RUBY: Syntax = Syntax {
    line_comments: &["#"],
    strings: QUOTES,
    keywords: "alias and begin break case class def defined do else elsif end ensure false for if \
        in module next nil not or puts redo require rescue retry return self super then true undef \
        unless until when while yield",
    names: true,
    ..PLAIN
};

const SQL: Syntax = Syntax {
    line_comments: &["--"],
    block_comment: Some(("/*", "*/")),
    strings: QUOTES,
    keywords: "add all alter and as asc begin between by case commit count create default delete \
        desc distinct drop else end exists false foreign from group having if in index inner \
        insert into is join key left like limit not null offset on or order outer primary \
        references replace returning right rollback select set table then true union unique update \
        values view when where with",
    ignore_case: true,
    ..PLAIN
};

const LUA: Syntax = Syntax {
    line_comments: &["--"],
    block_comment: Some(("--[[", "]]")),
    strings: &[("[[", "]]", true), ("\"", "\"", false), ("'", "'", false)],
    keywords: "and break do else elseif end false for function goto if in local nil not or repeat \
        require return self then true until while",
    names: true,
    ..PLAIN
};

const PHP: Syntax = Syntax {
    line_comments: &["//", "#"],
    block_comment: Some(("/*", "*/")),
    strings: QUOTES,
    keywords: "abstract and array as break case catch class const continue declare default do \
        echo else elseif empty extends false final finally fn for foreach function global if \
        implements include interface isset namespace new null or print private protected \
        public readonly require require_once return static switch this throw trait true try \
        unset use var while yield",
    names: true,
    ..PLAIN
};

const DOCKERFILE: Syntax = Syntax {
    line_comments: &["#"],
    strings: QUOTES,
    keywords: "add arg as cmd copy entrypoint env expose from healthcheck label maintainer \
        onbuild run shell stopsignal user volume workdir",
    ignore_case: true,
    ..PLAIN
};

const MAKE: Syntax = Syntax {
    line_comments: &["#"],
    strings: QUOTES,
    keywords: "define else endef endif export ifdef ifeq ifndef ifneq include override PHONY \
        unexport vpath",
    ..PLAIN
};

const JSON: Syntax = Syntax {
    line_comments: &["//"],
    block_comment: Some(("/*", "*/")),
    strings: C_STRINGS,
    keywords: "false null true",
    ..PLAIN
};

const YAML: Syntax = Syntax {
    line_comments: &["#"],
    strings: QUOTES,
    keywords: "false no null true yes",
    ..PLAIN
};

const TOML: Syntax = Syntax {
    line_comments: &["#", ";"],
    strings: TRIPLE_QUOTES,
    keywords: "false true",
    ..PLAIN
};

/// Only double quotes: an apostrophe in markup text would otherwise color the rest of the line.
const MARKUP: Syntax = Syntax {
    block_comment: Some(("<!--", "-->")),
    strings: C_STRINGS,
    tags: true,
    ..PLAIN
};

const CSS: Syntax = Syntax {
    line_comments: &["//"],
    block_comment: Some(("/*", "*/")),
    strings: QUOTES,
    ..PLAIN
};

enum Language {
    /// Its file extension and coloring.
    Code(&'static str, &'static Syntax),
    Diff,
    /// Known, but left uncolored.
    Plain(&'static str),
}

fn language_of(language: &str) -> Option<Language> {
    let code = |extension, syntax| Some(Language::Code(extension, syntax));
    match name(language).as_str() {
        "rust" | "rs" => code("rs", &RUST),
        "js" | "javascript" | "mjs" | "cjs" => code("js", &JS),
        "jsx" => code("jsx", &JS),
        "ts" | "typescript" | "mts" | "cts" => code("ts", &JS),
        "tsx" => code("tsx", &JS),
        "go" | "golang" => code("go", &GO),
        "c" | "h" => code("c", &C),
        "cpp" | "c++" | "cc" | "cxx" | "hpp" | "hh" | "cuda" => code("cpp", &C),
        "objc" | "objective-c" => code("m", &C),
        "java" => code("java", &JVM),
        "kotlin" | "kt" | "kts" => code("kt", &JVM),
        "swift" => code("swift", &JVM),
        "scala" => code("scala", &JVM),
        "cs" | "csharp" | "c#" => code("cs", &JVM),
        "dart" => code("dart", &JVM),
        "groovy" | "gradle" => code("groovy", &JVM),
        "python" | "py" | "python3" => code("py", &PYTHON),
        "sh" | "bash" | "shell" | "ksh" => code("sh", &SHELL),
        "zsh" => code("zsh", &SHELL),
        "fish" => code("fish", &SHELL),
        "ruby" | "rb" => code("rb", &RUBY),
        "sql" | "mysql" | "postgres" | "postgresql" | "psql" | "sqlite" | "plsql" => {
            code("sql", &SQL)
        }
        "json" | "jsonc" | "json5" => code("json", &JSON),
        "yaml" | "yml" => code("yaml", &YAML),
        "toml" => code("toml", &TOML),
        "ini" | "cfg" => code("ini", &TOML),
        "html" | "htm" | "xhtml" => code("html", &MARKUP),
        "xml" | "plist" => code("xml", &MARKUP),
        "svg" => code("svg", &MARKUP),
        "vue" => code("vue", &MARKUP),
        "svelte" => code("svelte", &MARKUP),
        "lua" => code("lua", &LUA),
        "php" => code("php", &PHP),
        "dockerfile" | "docker" | "containerfile" => code("dockerfile", &DOCKERFILE),
        "makefile" | "make" | "mk" => code("mk", &MAKE),
        "css" => code("css", &CSS),
        "scss" | "sass" => code("scss", &CSS),
        "less" => code("less", &CSS),
        "diff" | "patch" => Some(Language::Diff),
        "markdown" | "md" => Some(Language::Plain("md")),
        "text" | "txt" | "plaintext" | "console" | "output" | "log" => Some(Language::Plain("txt")),
        _ => None,
    }
}

/// Identifier bytes; non-ASCII counts, so `变量1` stays one word.
fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte >= 0x80
}

fn scan(syntax: &Syntax, code: &str) -> Vec<(Range<usize>, Token)> {
    let bytes = code.as_bytes();
    let at = |i: usize, s: &str| bytes[i..].starts_with(s.as_bytes());
    let mut tokens = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let start = i;
        // Block comments first: Lua's `--[[` also starts a line comment.
        let token =
            if let Some((open, close)) = syntax.block_comment.filter(|(open, _)| at(i, open)) {
                i = find(bytes, i + open.len(), close).map_or(bytes.len(), |end| end + close.len());
                Token::Comment
            } else if syntax.line_comments.iter().any(|comment| {
                at(i, comment)
                    && (!comment.starts_with('#') || i == 0 || bytes[i - 1].is_ascii_whitespace())
            }) {
                i = find(bytes, i, "\n").unwrap_or(bytes.len());
                Token::Comment
            } else if let Some(&(open, close, multiline)) =
                syntax.strings.iter().find(|(open, ..)| at(i, open))
            {
                i = string_end(bytes, i + open.len(), close, multiline);
                Token::String
            } else if syntax.char_literals && bytes[i] == b'\'' {
                match char_literal_end(code, i) {
                    Some(end) => {
                        i = end;
                        Token::String
                    }
                    None => {
                        i += 1;
                        continue;
                    }
                }
            } else if bytes[i].is_ascii_digit() {
                while i < bytes.len()
                    && (bytes[i].is_ascii_alphanumeric()
                        || bytes[i] == b'_'
                        || (bytes[i] == b'.' && bytes.get(i + 1).is_some_and(u8::is_ascii_digit)))
                {
                    i += 1;
                }
                Token::Number
            } else if is_word(bytes[i]) {
                while i < bytes.len() && is_word(bytes[i]) {
                    i += 1;
                }
                let word = &code[start..i];
                let keyword = syntax.keywords.split(' ').any(|keyword| {
                    if syntax.ignore_case {
                        keyword.eq_ignore_ascii_case(word)
                    } else {
                        keyword == word
                    }
                });
                let tag =
                    syntax.tags && (code[..start].ends_with('<') || code[..start].ends_with("</"));
                if keyword || tag {
                    Token::Keyword
                } else if !syntax.names {
                    continue;
                } else if at(i, "(") || at(i, "!(") {
                    if bytes[i] == b'!' {
                        i += 1;
                    }
                    Token::Function
                } else if word.as_bytes()[0].is_ascii_uppercase()
                    && word.bytes().any(|b| b.is_ascii_lowercase())
                {
                    Token::Type
                } else {
                    continue;
                }
            } else {
                i += 1;
                continue;
            };
        tokens.push((start..i, token));
    }
    tokens
}

fn find(bytes: &[u8], from: usize, needle: &str) -> Option<usize> {
    bytes[from..]
        .windows(needle.len())
        .position(|window| window == needle.as_bytes())
        .map(|offset| from + offset)
}

/// Past the closer; a single-line string stops before the line break.
fn string_end(bytes: &[u8], from: usize, close: &str, multiline: bool) -> usize {
    let mut i = from;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i += 2;
        } else if bytes[i..].starts_with(close.as_bytes()) {
            return i + close.len();
        } else if bytes[i] == b'\n' && !multiline {
            return i;
        } else {
            i += 1;
        }
    }
    bytes.len()
}

/// `'x'`, `'中'` or an escape like `'\n'` and `'\u{1F600}'`; `None` for a lifetime.
fn char_literal_end(code: &str, quote: usize) -> Option<usize> {
    let body = quote + 1;
    let mut chars = code[body..].char_indices();
    let close = match chars.next()? {
        (_, '\\') => {
            chars.next()?;
            chars
                .take(10)
                .find(|&(_, c)| c == '\'' || c == '\n')
                .filter(|&(_, c)| c == '\'')?
        }
        (_, '\'' | '\n') => return None,
        _ => chars.next().filter(|&(_, c)| c == '\'')?,
    };
    Some(body + close.0 + 1)
}

fn diff(code: &str) -> Vec<(Range<usize>, Token)> {
    let mut tokens = Vec::new();
    let mut start = 0;
    for line in code.split_inclusive('\n') {
        let text = line.trim_end_matches(['\n', '\r']);
        let token = if text.starts_with("@@") {
            Some(Token::Keyword)
        } else if text.starts_with('+') {
            Some(Token::Added)
        } else if text.starts_with('-') {
            Some(Token::Removed)
        } else {
            None
        };
        if let Some(token) = token {
            tokens.push((start..start + text.len(), token));
        }
        start += line.len();
    }
    tokens
}
