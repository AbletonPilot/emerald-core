use super::*;

fn names(parsed: &Parsed) -> Vec<(&str, &str, &str, usize)> {
    parsed
        .packages
        .iter()
        .map(|p| (p.ecosystem, p.name.as_str(), p.version.as_str(), p.line))
        .collect()
}

fn parsed(kind: Kind, text: &str) -> Parsed {
    parse(kind, text).expect("fixture parses")
}

#[test]
fn file_names_map_to_formats() {
    assert_eq!(kind("web/package-lock.json"), Some(Kind::NpmLock));
    assert_eq!(kind("pnpm-lock.yaml"), Some(Kind::Pnpm));
    assert_eq!(kind("api/requirements-dev.txt"), Some(Kind::Requirements));
    assert_eq!(kind("requirements/base.txt"), Some(Kind::Requirements));
    assert_eq!(kind("docs/notes.txt"), None);
    assert_eq!(kind("go.sum"), None);
    assert!(is_unsupported("app/Gemfile.lock"));
    assert!(!is_unsupported("Cargo.lock"));
}

#[test]
fn npm_v3_keeps_registry_packages_and_drops_project_links_and_private_sources() {
    let text = r#"{
  "name": "secret-project",
  "lockfileVersion": 3,
  "packages": {
    "": { "name": "secret-project", "version": "1.0.0" },
    "node_modules/lodash": {
      "version": "4.17.20",
      "resolved": "https://registry.npmjs.org/lodash/-/lodash-4.17.20.tgz"
    },
    "node_modules/a/node_modules/@scope/b": { "version": "2.0.0" },
    "node_modules/internal-ui": {
      "version": "3.0.0",
      "resolved": "https://npm.internal.example/internal-ui-3.0.0.tgz"
    },
    "node_modules/ws-member": { "resolved": "packages/ws-member", "link": true },
    "packages/ws-member": { "name": "ws-member", "version": "0.1.0" },
    "node_modules/from-git": { "version": "1.0.0", "resolved": "git+ssh://git@github.com/x/y.git#abc" }
  }
}"#;
    let lock = parsed(Kind::NpmLock, text);
    let mut got = names(&lock);
    got.sort();
    assert_eq!(
        got,
        [
            ("npm", "@scope/b", "2.0.0", 10),
            ("npm", "lodash", "4.17.20", 6)
        ]
    );
}

#[test]
fn npm_v1_walks_nested_dependencies() {
    let text = r#"{"lockfileVersion":1,"dependencies":{
        "minimist":{"version":"0.0.8","resolved":"https://registry.npmjs.org/minimist/-/minimist-0.0.8.tgz",
          "dependencies":{"inner":{"version":"1.2.3"}}},
        "local":{"version":"file:../local"}}}"#;
    let lock = parsed(Kind::NpmLock, text);
    let mut got = names(&lock);
    got.sort();
    assert_eq!(
        got,
        [
            ("npm", "inner", "1.2.3", 0),
            ("npm", "minimist", "0.0.8", 0)
        ]
    );
}

#[test]
fn pnpm_reads_v5_v6_and_v9_keys() {
    let text = "lockfileVersion: '9.0'\n\nimporters:\n  .:\n    dependencies:\n      lodash:\n\npackages:\n\n  lodash@4.17.20:\n    resolution: {integrity: sha512-x}\n\n  '@babel/core@7.0.0(peer@1.0.0)':\n    resolution: {integrity: sha512-y}\n\n  /old-style/1.2.3_react@18.0.0:\n    resolution: {integrity: sha512-z}\n\n  local@file:../local:\n    resolution: {directory: ../local}\n\nsnapshots:\n\n  lodash@4.17.20: {}\n";
    assert_eq!(
        names(&parsed(Kind::Pnpm, text)),
        [
            ("npm", "lodash", "4.17.20", 10),
            ("npm", "@babel/core", "7.0.0", 13),
            ("npm", "old-style", "1.2.3", 16),
        ]
    );
}

#[test]
fn yarn_v1_and_berry_keep_only_npm_registry_entries() {
    let v1 = "# yarn lockfile v1\n\n\"@types/node@^18.0.0\", \"@types/node@^18.1.0\":\n  version \"18.2.0\"\n  resolved \"https://registry.yarnpkg.com/@types/node/-/node-18.2.0.tgz\"\n\nprivate@^1.0.0:\n  version \"1.0.0\"\n  resolved \"https://npm.corp.example/private-1.0.0.tgz\"\n";
    assert_eq!(
        names(&parsed(Kind::Yarn, v1)),
        [("npm", "@types/node", "18.2.0", 3)]
    );

    let berry = "__metadata:\n  version: 6\n\n\"lodash@npm:^4.17.0\":\n  version: 4.17.20\n  resolution: \"lodash@npm:4.17.20\"\n\n\"app@workspace:.\":\n  version: 0.0.0-use.local\n  resolution: \"app@workspace:.\"\n";
    assert_eq!(
        names(&parsed(Kind::Yarn, berry)),
        [("npm", "lodash", "4.17.20", 4)]
    );
}

#[test]
fn cargo_keeps_crates_io_and_drops_workspace_and_git_packages() {
    let text = "version = 3\n\n[[package]]\nname = \"app\"\nversion = \"0.1.0\"\n\n[[package]]\nname = \"time\"\nversion = \"0.1.43\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"ca8a50ef2360fbd1eeb0ecd46795a87a19024eb4b53c5dc916ca1fd95fe62438\"\n\n[[package]]\nname = \"forked\"\nversion = \"1.0.0\"\nsource = \"git+https://github.com/x/forked#0123456789abcdef0123456789abcdef01234567\"\n";
    assert_eq!(
        names(&parsed(Kind::Cargo, text)),
        [("crates.io", "time", "0.1.43", 8)]
    );
}

#[test]
fn poetry_and_uv_keep_public_index_packages() {
    let poetry = "[[package]]\nname = \"django\"\nversion = \"3.2.0\"\n\n[[package]]\nname = \"internal\"\nversion = \"1.0.0\"\n\n[package.source]\ntype = \"legacy\"\nurl = \"https://pypi.corp.example/simple\"\nreference = \"corp\"\n";
    assert_eq!(
        names(&parsed(Kind::Poetry, poetry)),
        [("PyPI", "django", "3.2.0", 2)]
    );

    let uv = "version = 1\n\n[[package]]\nname = \"myapp\"\nversion = \"0.1.0\"\nsource = { editable = \".\" }\n\n[[package]]\nname = \"requests\"\nversion = \"2.19.0\"\nsource = { registry = \"https://pypi.org/simple\" }\n";
    assert_eq!(
        names(&parsed(Kind::Uv, uv)),
        [("PyPI", "requests", "2.19.0", 9)]
    );
}

#[test]
fn requirements_query_exact_pins_and_count_the_rest() {
    let text = "# app\nDjango==3.2.0  # web\nrequests[security]==2.19.0 ; python_version >= \"3.8\" --hash=sha256:abc\nflask>=2.0\nnumpy==1.*\n-r base.txt\n-e .\npkg @ https://example.com/pkg.whl\n";
    let parsed = parsed(Kind::Requirements, text);
    assert_eq!(
        names(&parsed),
        [
            ("PyPI", "Django", "3.2.0", 2),
            ("PyPI", "requests", "2.19.0", 3)
        ]
    );
    assert_eq!(parsed.unpinned, 2);
}

#[test]
fn go_mod_reads_requires_and_applies_replacements() {
    let text = "module example.com/secret\n\ngo 1.22\n\nrequire (\n\tgolang.org/x/net v0.7.0\n\texample.com/local v1.0.0 // indirect\n\tgithub.com/old/mod v1.0.0\n)\n\nrequire github.com/single/mod v2.3.4+incompatible\n\nreplace example.com/local => ../local\n\nreplace github.com/old/mod v1.0.0 => github.com/new/mod v1.2.0\n";
    assert_eq!(
        names(&parsed(Kind::GoMod, text)),
        [
            ("Go", "golang.org/x/net", "0.7.0", 6),
            ("Go", "github.com/new/mod", "1.2.0", 8),
            ("Go", "github.com/single/mod", "2.3.4+incompatible", 11),
        ]
    );
}

#[test]
fn broken_json_lockfile_is_reported_as_unreadable() {
    assert_eq!(parse(Kind::NpmLock, "{ not json"), None);
    assert_eq!(parse(Kind::Cargo, "[[package]\nname="), None);
}
