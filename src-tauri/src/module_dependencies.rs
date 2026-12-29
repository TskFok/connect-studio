//! 检查后端模块的依赖方向：外壳 / 启动 / 整体备份 → 各工作台 → 公共层。
//!
//! 从 `lib.rs` 沿 `mod` 声明读取全部源文件，不受 `cfg` 影响，因此在任一平台上都能检查
//! 所有平台的代码。源码先转为词法单元再查找路径：注释和字符串不会误报，宏参数中的路径也不会漏检。
//!
//! 只解析以 `crate`、`self`、`super` 开头的路径。引用其他顶层模块必须先写出这样的路径，
//! 引入整个 crate 根（`use crate::*`、`use crate as root`）时无法继续追踪，直接视为违规。

use proc_macro2::{Delimiter, Group, TokenStream, TokenTree};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Layer {
    /// 可以引用任何模块。`lib.rs` 自身的内容也属于外壳。
    /// 例外是整体备份 `backup`：只能引用各工作台的 `backup` 模块，
    /// 不能直接使用工作台的存储函数、锁和文件格式；测试代码不受此限制。
    Shell,
    /// 只能引用公共层和同名工作台；测试代码可以引用其他工作台。
    Workspace(&'static str),
    /// 只能引用公共层，测试代码也不例外。
    Shared,
}

/// `lib.rs` 中每个顶层模块所属的层，新增顶层模块时在此登记。
const MODULES: &[(&str, Layer)] = &[
    ("backup", Layer::Shell),
    ("local_network", Layer::Shell),
    ("macos_menu", Layer::Shell),
    ("module_dependencies", Layer::Shell),
    ("startup", Layer::Shell),
    ("terminal", Layer::Workspace("终端")),
    ("db_ws", Layer::Workspace("数据库")),
    ("redis_ws", Layer::Workspace("Redis")),
    ("es", Layer::Workspace("Elasticsearch")),
    ("api_ws", Layer::Workspace("接口")),
    ("shared", Layer::Shared),
];

/// 暂时允许的违规引用。`from` 与 `to` 是不含 `crate::` 的模块路径，包含其下级。
struct Exception {
    from: &'static str,
    to: &'static str,
    reason: &'static str,
}

/// 不再需要的条目会使测试失败。
const EXCEPTIONS: &[Exception] = &[];

/// 源码中的一处引用，路径均不含 `crate`。`target` 为空表示 crate 根。
#[derive(Debug, Clone, PartialEq, Eq)]
struct Reference {
    file: PathBuf,
    line: usize,
    from: Vec<String>,
    target: Vec<String>,
    test: bool,
}

/// `mod name;` 声明。
struct ChildModule {
    module: Vec<String>,
    path: Option<String>,
    test: bool,
}

/// 单个文件的扫描结果。
struct Scanner<'a> {
    file: &'a Path,
    references: Vec<Reference>,
    children: Vec<ChildModule>,
}

fn ident(token: Option<&TokenTree>) -> Option<String> {
    match token {
        Some(TokenTree::Ident(ident)) => {
            let name = ident.to_string();
            Some(name.strip_prefix("r#").map_or(name.clone(), str::to_owned))
        }
        _ => None,
    }
}

fn is_punct(token: Option<&TokenTree>, expected: char) -> bool {
    matches!(token, Some(TokenTree::Punct(punct)) if punct.as_char() == expected)
}

fn is_path_separator(tokens: &[TokenTree], at: usize) -> bool {
    is_punct(tokens.get(at), ':') && is_punct(tokens.get(at + 1), ':')
}

fn group(token: Option<&TokenTree>, delimiter: Delimiter) -> Option<&Group> {
    match token {
        Some(TokenTree::Group(group)) if group.delimiter() == delimiter => Some(group),
        _ => None,
    }
}

fn collect(group: &Group) -> Vec<TokenTree> {
    group.stream().into_iter().collect()
}

/// 普通字符串字面量的内容。
fn string_literal(token: Option<&TokenTree>) -> Option<String> {
    let Some(TokenTree::Literal(literal)) = token else {
        return None;
    };
    let text = literal.to_string();
    Some(text.strip_prefix('"')?.strip_suffix('"')?.to_owned())
}

/// `cfg` 条件是否只在测试构建中成立；无法确定时返回 `false`，按生产代码检查。
fn implies_test(predicate: &[TokenTree]) -> bool {
    let nested = |group: &Group| -> Vec<bool> {
        collect(group)
            .split(|token| is_punct(Some(token), ','))
            .filter(|part| !part.is_empty())
            .map(implies_test)
            .collect()
    };
    match predicate {
        [TokenTree::Ident(name)] => name == "test",
        [TokenTree::Ident(name), TokenTree::Group(group)] if name == "all" => {
            nested(group).contains(&true)
        }
        [TokenTree::Ident(name), TokenTree::Group(group)] if name == "any" => {
            let parts = nested(group);
            !parts.is_empty() && !parts.contains(&false)
        }
        _ => false,
    }
}

fn is_test_attribute(attribute: &[TokenTree]) -> bool {
    ident(attribute.first()).as_deref() == Some("cfg")
        && group(attribute.get(1), Delimiter::Parenthesis)
            .is_some_and(|predicate| implies_test(&collect(predicate)))
}

/// 从 `start` 开始的条目在何处结束。只会偏早，不会偏晚：
/// 偏早时测试代码被当作生产代码，结果是误报而不是漏检。
fn item_end(tokens: &[TokenTree], start: usize) -> usize {
    let mut at = start;
    while is_punct(tokens.get(at), '#') {
        at += 2;
    }
    if ident(tokens.get(at)).as_deref() == Some("pub") {
        at += 1;
        if group(tokens.get(at), Delimiter::Parenthesis).is_some() {
            at += 1;
        }
    }
    let keyword = ident(tokens.get(at)).unwrap_or_default();
    let is_item = [
        "async", "const", "enum", "extern", "fn", "impl", "mod", "static", "struct", "trait",
        "type", "union", "unsafe", "use",
    ]
    .contains(&keyword.as_str());
    while let Some(token) = tokens.get(at) {
        at += 1;
        let ends = match token {
            TokenTree::Punct(punct) => {
                punct.as_char() == ';' || (punct.as_char() == ',' && !is_item)
            }
            TokenTree::Group(group) => group.delimiter() == Delimiter::Brace && keyword != "use",
            _ => false,
        };
        if ends {
            break;
        }
    }
    at
}

/// 把相对路径转为从 crate 根开始的路径；不以 `crate`、`self`、`super` 开头时返回 `None`。
fn resolve(module: &[String], path: &[String]) -> Option<Vec<String>> {
    let mut target = match path.first()?.as_str() {
        "crate" => Vec::new(),
        "self" | "super" => module.to_vec(),
        _ => return None,
    };
    for segment in path {
        match segment.as_str() {
            "crate" | "self" => {}
            "super" => {
                target.pop();
            }
            name => target.push(name.to_owned()),
        }
    }
    Some(target)
}

impl Scanner<'_> {
    fn scan(&mut self, tokens: &[TokenTree], module: &[String], mut test: bool) {
        let mut test_until = 0;
        let mut path = None;
        let mut at = 0;
        while let Some(token) = tokens.get(at) {
            let in_test = test || at < test_until;
            let next = tokens.get(at + 1);
            match token {
                TokenTree::Punct(punct) if punct.as_char() == '#' => {
                    let inner = is_punct(next, '!');
                    let content = tokens.get(at + 1 + usize::from(inner));
                    if let Some(content) = group(content, Delimiter::Bracket) {
                        let attribute = collect(content);
                        at += 2 + usize::from(inner);
                        if is_test_attribute(&attribute) {
                            if inner {
                                test = true;
                            } else {
                                test_until = test_until.max(item_end(tokens, at));
                            }
                        }
                        if ident(attribute.first()).as_deref() == Some("path") {
                            path = string_literal(attribute.get(2));
                        }
                        if ident(attribute.first()).as_deref() != Some("doc") {
                            self.scan(&attribute, module, in_test);
                            self.scan_strings(&attribute, module, in_test);
                        }
                        continue;
                    }
                }
                TokenTree::Group(group) => self.scan(&collect(group), module, in_test),
                TokenTree::Ident(_) => match ident(Some(token)).unwrap().as_str() {
                    "mod" => {
                        if let Some(name) = ident(next) {
                            let mut child = module.to_vec();
                            child.push(name);
                            if let Some(body) = group(tokens.get(at + 2), Delimiter::Brace) {
                                self.scan(&collect(body), &child, in_test);
                            } else {
                                self.children.push(ChildModule {
                                    module: child,
                                    path: path.take(),
                                    test: in_test,
                                });
                            }
                            at += 3;
                            continue;
                        }
                    }
                    // `impl Trait + use<'a>` 不是导入。
                    "use" if !is_punct(next, '<') => {
                        at = self.scan_path(tokens, at + 1, &[], module, in_test);
                        continue;
                    }
                    // `pub(in super::super)` 只限定可见范围。
                    "pub" => {
                        let scope = group(next, Delimiter::Parenthesis).map(collect);
                        if scope.is_some_and(|scope| ident(scope.first()).as_deref() == Some("in"))
                        {
                            at += 2;
                            continue;
                        }
                    }
                    "crate" | "self" | "super" if is_path_separator(tokens, at + 1) => {
                        at = self.scan_path(tokens, at, &[], module, in_test);
                        continue;
                    }
                    _ => {}
                },
                _ => {}
            }
            at += 1;
        }
    }

    /// 属性的字符串参数也可以是路径，如 `#[serde(with = "crate::a::b")]`。
    fn scan_strings(&mut self, attribute: &[TokenTree], module: &[String], test: bool) {
        for token in attribute {
            if let TokenTree::Group(group) = token {
                self.scan_strings(&collect(group), module, test);
            }
            let Some(text) = string_literal(Some(token)) else {
                continue;
            };
            let Ok(stream) = TokenStream::from_str(&text) else {
                continue;
            };
            let known = self.references.len();
            self.scan(&stream.into_iter().collect::<Vec<_>>(), module, test);
            for reference in &mut self.references[known..] {
                reference.line = token.span().start().line;
            }
        }
    }

    /// 读取一条路径，展开其中的花括号，返回路径之后的位置。
    fn scan_path(
        &mut self,
        tokens: &[TokenTree],
        start: usize,
        prefix: &[String],
        module: &[String],
        test: bool,
    ) -> usize {
        let mut path = prefix.to_vec();
        let mut at = start;
        if is_path_separator(tokens, at) {
            at += 2;
        }
        loop {
            if let Some(group) = group(tokens.get(at), Delimiter::Brace) {
                for part in collect(group).split(|token| is_punct(Some(token), ',')) {
                    if !part.is_empty() {
                        self.scan_path(part, 0, &path, module, test);
                    }
                }
                return at + 1;
            }
            let Some(name) = ident(tokens.get(at)) else {
                break;
            };
            path.push(name);
            at += 1;
            if !is_path_separator(tokens, at) {
                break;
            }
            at += 2;
        }
        if let Some(target) = resolve(module, &path) {
            self.references.push(Reference {
                file: self.file.to_owned(),
                line: tokens[start].span().start().line,
                from: module.to_vec(),
                target,
                test,
            });
        }
        at
    }
}

fn scan_source<'a>(source: &str, file: &'a Path, module: &[String], test: bool) -> Scanner<'a> {
    let tokens = TokenStream::from_str(source)
        .unwrap_or_else(|error| panic!("无法解析 {}：{error}", file.display()));
    let mut scanner = Scanner {
        file,
        references: Vec::new(),
        children: Vec::new(),
    };
    scanner.scan(&tokens.into_iter().collect::<Vec<_>>(), module, test);
    scanner
}

struct SourceTree {
    references: Vec<Reference>,
    modules: BTreeSet<String>,
    files: BTreeSet<PathBuf>,
}

/// 从 `lib.rs` 开始读取全部模块，文件位置的规则与 rustc 相同。
fn load_sources(root: &Path) -> SourceTree {
    let mut tree = SourceTree {
        references: Vec::new(),
        modules: BTreeSet::new(),
        files: BTreeSet::new(),
    };
    // 文件、模块路径、子模块所在目录、是否只用于测试。
    let mut pending = vec![(root.join("lib.rs"), Vec::new(), root.to_owned(), false)];
    while let Some((file, module, directory, test)) = pending.pop() {
        let source = std::fs::read_to_string(&file)
            .unwrap_or_else(|error| panic!("无法读取 {}：{error}", file.display()));
        let scanner = scan_source(&source, &file, &module, test);
        tree.references.extend(scanner.references);
        for child in scanner.children {
            let (name, inline) = child.module[module.len()..].split_last().unwrap();
            let base = inline
                .iter()
                .fold(directory.clone(), |dir, name| dir.join(name));
            let (path, child_directory) = if let Some(path) = child.path {
                let base = if inline.is_empty() {
                    file.parent().unwrap().to_owned()
                } else {
                    base
                };
                let path = base.join(path);
                let child_directory = path.parent().unwrap().to_owned();
                (path, child_directory)
            } else {
                let nested = base.join(name);
                let path = base.join(format!("{name}.rs"));
                if path.exists() {
                    (path, nested)
                } else {
                    (nested.join("mod.rs"), nested)
                }
            };
            if module.is_empty() {
                tree.modules.insert(child.module[0].clone());
            }
            pending.push((path, child.module, child_directory, child.test));
        }
        tree.files.insert(file);
    }
    tree
}

fn is_allowed(layers: &BTreeMap<&str, Layer>, reference: &Reference) -> bool {
    if reference.from.first().map(String::as_str) == Some("backup") && !reference.test {
        // `lib.rs` 会引入工作台的内容，因此 crate 根和未登记的名称也不能引用。
        let target = reference.target.first();
        return match target.and_then(|name| layers.get(name.as_str())) {
            Some(Layer::Workspace(_)) => {
                reference.target.get(1).map(String::as_str) == Some("backup")
            }
            Some(_) => true,
            None => false,
        };
    }
    let layer = |path: &[String]| {
        path.first()
            .and_then(|name| layers.get(name.as_str()).copied())
            // crate 根，以及直接定义在 `lib.rs` 中的内容。
            .unwrap_or(Layer::Shell)
    };
    match (layer(&reference.from), layer(&reference.target)) {
        (Layer::Shell, _) | (_, Layer::Shared) => true,
        (Layer::Workspace(from), Layer::Workspace(to)) => from == to || reference.test,
        _ => false,
    }
}

/// 返回全部问题；没有问题时为空。
fn check(references: &[Reference], exceptions: &[Exception]) -> Vec<String> {
    let layers = BTreeMap::from_iter(MODULES.iter().copied());
    let mut used = vec![false; exceptions.len()];
    let mut problems = Vec::new();
    for reference in references {
        if is_allowed(&layers, reference) {
            continue;
        }
        let within = |path: &[String], prefix: &str| {
            let prefix: Vec<_> = prefix.split("::").collect();
            path.len() >= prefix.len() && path.iter().zip(&prefix).all(|(a, b)| a == b)
        };
        let excepted = exceptions.iter().position(|exception| {
            within(&reference.from, exception.from) && within(&reference.target, exception.to)
        });
        match excepted {
            Some(index) => used[index] = true,
            None => problems.push(format!(
                "{}:{} {} 不能引用 {}",
                reference.file.display(),
                reference.line,
                reference.from.join("::"),
                match reference.target.join("::") {
                    target if target.is_empty() => "整个 crate 根".to_owned(),
                    target => target,
                },
            )),
        }
    }
    for (exception, used) in exceptions.iter().zip(used) {
        let label = format!("例外 {} → {}", exception.from, exception.to);
        if !used {
            problems.push(format!("{label} 已不需要，请删除"));
        }
        if exception.reason.trim().is_empty() {
            problems.push(format!("{label} 没有注明原因"));
        }
    }
    problems
}

fn rust_files(directory: &Path, files: &mut BTreeSet<PathBuf>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, files);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            files.insert(path);
        }
    }
}

#[test]
fn modules_follow_the_dependency_direction() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let tree = load_sources(&root);

    // 漏读的文件不会被检查，因此必须读到除程序入口外的全部文件。
    let mut files = BTreeSet::new();
    rust_files(&root, &mut files);
    files.remove(&root.join("main.rs"));
    assert_eq!(tree.files, files, "有源文件未经 mod 声明读取");

    let registered = MODULES.iter().map(|(name, _)| (*name).to_owned()).collect();
    assert_eq!(tree.modules, registered, "顶层模块须在 MODULES 中登记");

    let problems = check(&tree.references, EXCEPTIONS);
    assert!(problems.is_empty(), "\n{}", problems.join("\n"));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(text: &str) -> Vec<String> {
        text.split("::")
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
            .collect()
    }

    /// 指定模块中的引用，测试代码中的引用以 `test ` 开头。
    fn references(module: &str, source: &str) -> Vec<String> {
        scan_source(source, Path::new("fixture.rs"), &path(module), false)
            .references
            .iter()
            .map(|reference| {
                let prefix = if reference.test { "test " } else { "" };
                format!("{prefix}{}", reference.target.join("::"))
            })
            .collect()
    }

    #[test]
    fn finds_every_way_to_name_another_module() {
        let cases: &[(&str, &[&str])] = &[
            ("use crate::es::a;", &["es::a"]),
            ("pub(crate) use crate::es::a as b;", &["es::a"]),
            (
                "use crate::{es, terminal::{self, db::{x, y}}};",
                &["es", "terminal", "terminal::db::x", "terminal::db::y"],
            ),
            (
                "use {crate::es::a, super::super::terminal as t};",
                &["es::a", "terminal"],
            ),
            ("use super::super::{es::*, terminal};", &["es", "terminal"]),
            ("use super::{super::es::a, b};", &["es::a", "redis_ws::b"]),
            ("use self::super::super::es;", &["es"]),
            ("use crate::r#es::r#type;", &["es::type"]),
            (
                "fn f() -> crate::es::A { super::super::es::g::<u8>() }",
                &["es::A", "es::g"],
            ),
            (
                "impl crate::es::T for S { type A = <crate::es::B as X>::C; }",
                &["es::T", "es::B"],
            ),
            (
                "mod inner { mod deep { use super::super::super::super::es::a; } }",
                &["es::a"],
            ),
            (
                "fn f() { mod inner { use super::super::super::es; } }",
                &["es"],
            ),
            (
                "struct S(pub (crate::es::A, u8), pub(crate) crate::es::B);",
                &["es::A", "es::B"],
            ),
            // 宏参数、宏定义与属性。
            (r#"fn f() { log::info!("{}", crate::es::A); }"#, &["es::A"]),
            ("collect![super::super::es::{a, b}];", &["es::a", "es::b"]),
            ("macro_rules! m { () => { $crate::es::a() }; }", &["es::a"]),
            ("#[derive(crate::es::D)] struct S;", &["es::D"]),
            (
                r#"#[serde(with = "crate::es::codec")] struct S;"#,
                &["es::codec"],
            ),
            // 平台限定的代码同样检查。
            ("#[cfg(windows)] use crate::es::a;", &["es::a"]),
        ];
        for (source, expected) in cases {
            assert_eq!(references("redis_ws::ssh", source), *expected, "{source}");
        }
    }

    #[test]
    fn importing_the_crate_root_is_reported_as_such() {
        for source in [
            "use crate::*;",
            "use super::*;",
            "use crate as root;",
            "use crate::{self as root};",
            "use super as root;",
            "macro_rules! m { ($name:ident) => { crate::$name::f() }; }",
        ] {
            assert_eq!(references("es", source), [""], "{source}");
        }
    }

    #[test]
    fn ignores_text_that_is_not_a_reference() {
        for source in [
            "// use crate::es::a;",
            "/* crate::es::a */",
            "/// 见 [`crate::es::a`]\nstruct S;",
            "//! crate::es::a",
            r##"const A: &str = "crate::es::a"; const B: &str = r#"use crate::es;"#;"##,
            "pub(crate) fn f() {} pub(super) fn g() {} pub(in super::super) fn h() {}",
            "fn f(&self) -> impl Iterator + use<'_> { self.items() }",
            // 本模块内的名称或外部 crate，不是顶层模块。
            "use es::a; fn f() { terminal::g(); }",
            "use ::es::a;",
        ] {
            assert!(references("redis_ws::ssh", source).is_empty(), "{source}");
        }
        assert_eq!(
            references("es::a", "use super::ssh_transport::b;"),
            ["es::ssh_transport::b"]
        );
    }

    #[test]
    fn only_code_limited_to_test_builds_counts_as_test() {
        let cases: &[(&str, &[&str])] = &[
            ("#[cfg(test)] mod tests { use crate::es::a; } use crate::es::b;", &[
                "test es::a",
                "es::b",
            ]),
            ("#[cfg(test)] use crate::{es::a, es::b}; use crate::es::c;", &[
                "test es::a",
                "test es::b",
                "es::c",
            ]),
            ("#[cfg(test)] #[allow(x)] pub(crate) fn f<A, B>() { crate::es::a() } fn g() { crate::es::b() }", &[
                "test es::a",
                "es::b",
            ]),
            ("struct S { #[cfg(test)] pub a: crate::es::A, pub b: crate::es::B }", &[
                "test es::A",
                "es::B",
            ]),
            ("fn f() { #[cfg(test)] crate::es::a(); crate::es::b(); }", &["test es::a", "es::b"]),
            ("#![cfg(test)] use crate::es::a;", &["test es::a"]),
            ("#[cfg(all(test, unix))] use crate::es::a;", &["test es::a"]),
            ("#[cfg(any(test, unix))] use crate::es::a;", &["es::a"]),
            ("#[cfg(not(test))] use crate::es::a;", &["es::a"]),
            (r#"#[cfg(feature = "test")] use crate::es::a;"#, &["es::a"]),
            ("#[cfg_attr(test, allow(x))] use crate::es::a;", &["es::a"]),
        ];
        for (source, expected) in cases {
            assert_eq!(references("redis_ws", source), *expected, "{source}");
        }
    }

    #[test]
    fn follows_module_files_like_rustc() {
        let directory = tempfile::tempdir().unwrap();
        let root = directory.path();
        for (file, source) in [
            (
                "lib.rs",
                "mod es; #[cfg(test)] mod checks; #[cfg(windows)] mod shared;",
            ),
            (
                "es/mod.rs",
                r#"mod a; #[cfg(test)] #[path = "a_tests.rs"] mod tests;"#,
            ),
            (
                "es/a.rs",
                r#"mod b; mod inline { mod c; } #[path = "moved/d.rs"] mod d;"#,
            ),
            ("es/a_tests.rs", "use super::a;"),
            ("es/a/b.rs", "use super::super::x;"),
            ("es/a/inline/c.rs", "use super::super::super::x;"),
            ("es/moved/d.rs", "mod e;"),
            (
                "es/moved/e.rs",
                "use super::super::super::super::shared::f;",
            ),
            ("checks.rs", "mod nested;"),
            ("checks/nested.rs", "use crate::es;"),
            ("shared.rs", "use super::es;"),
        ] {
            let file = root.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, source).unwrap();
        }
        let tree = load_sources(root);
        let mut files = BTreeSet::new();
        rust_files(root, &mut files);
        assert_eq!(tree.files, files);
        assert_eq!(
            tree.modules,
            ["checks", "es", "shared"].map(str::to_owned).into()
        );
        let mut found: Vec<_> = tree
            .references
            .iter()
            .map(|r| format!("{} {} {}", r.from.join("::"), r.target.join("::"), r.test))
            .collect();
        found.sort();
        assert_eq!(
            found,
            [
                "checks::nested es true",
                "es::a::b es::x false",
                "es::a::d::e shared::f false",
                "es::a::inline::c es::x false",
                "es::tests es::a true",
                "shared es false",
            ]
        );
    }

    fn reference(from: &str, target: &str, test: bool) -> Reference {
        Reference {
            file: "fixture.rs".into(),
            line: 7,
            from: path(from),
            target: path(target),
            test,
        }
    }

    #[test]
    fn only_downward_references_are_allowed() {
        for (from, target, production, test) in [
            ("startup", "es::a", true, true),
            ("backup", "es::backup", true, true),
            ("backup::a", "es::backup::b", true, true),
            ("backup", "shared::backup", true, true),
            ("backup", "startup", true, true),
            ("backup", "es", false, true),
            ("backup", "es::a", false, true),
            ("backup", "es::backup_a", false, true),
            ("backup::a", "es::a::backup", false, true),
            ("backup", "settings", false, true),
            ("backup", "", false, true),
            ("", "terminal", true, true),
            ("es", "shared::tls", true, true),
            ("es::a", "es::b", true, true),
            ("api_ws::http_client", "api_ws::store", true, true),
            ("shared::tls", "shared::logging", true, true),
            ("es", "terminal::db", false, true),
            ("api_ws::ws_client", "db_ws", false, true),
            ("es", "backup", false, false),
            ("es", "AppInfo", false, false),
            ("es", "", false, false),
            ("shared::tls", "es", false, false),
            ("shared", "startup", false, false),
            ("shared", "", false, false),
        ] {
            for (is_test, allowed) in [(false, production), (true, test)] {
                let problems = check(&[reference(from, target, is_test)], &[]);
                assert_eq!(problems.is_empty(), allowed, "{from} → {target} {is_test}");
            }
        }
        assert_eq!(
            check(&[reference("es::a", "terminal::db", false)], &[]),
            ["fixture.rs:7 es::a 不能引用 terminal::db"]
        );
    }

    #[test]
    fn exceptions_must_match_a_violation_and_give_a_reason() {
        let exception = |from, to, reason| Exception { from, to, reason };
        let violation = [reference("es::a::b", "terminal::db::x", false)];
        assert!(check(&violation, &[exception("es::a", "terminal::db", "原因")]).is_empty());

        // 只按完整的模块名匹配；不匹配的例外既不放行，也会被指出。
        let problems = check(&violation, &[exception("es::a", "terminal::d", "原因")]);
        assert_eq!(problems.len(), 2, "{problems:?}");
        // 本来就允许的引用不需要例外。
        let allowed = [reference("es", "shared", false)];
        let problems = check(&allowed, &[exception("es", "shared", "原因")]);
        assert!(problems[0].contains("已不需要"), "{problems:?}");
        let problems = check(&violation, &[exception("es", "terminal", " ")]);
        assert!(problems[0].contains("没有注明原因"), "{problems:?}");
    }
}
