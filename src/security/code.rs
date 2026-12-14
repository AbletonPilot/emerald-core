//! Tree-sitter languages for ast-grep patterns. Adapted from ast-grep
//! (`crates/language/src/lib.rs` `impl_lang!`, MIT) at e838064.

use ast_grep_core::matcher::{Pattern, PatternBuilder, PatternError};
use ast_grep_core::tree_sitter::{LanguageExt, StrDoc, TSLanguage};
use ast_grep_core::Language;

macro_rules! language {
    ($name:ident, $grammar:expr) => {
        #[derive(Clone, Copy, Debug)]
        pub(crate) struct $name;

        impl Language for $name {
            fn kind_to_id(&self, kind: &str) -> u16 {
                self.get_ts_language().id_for_node_kind(kind, true)
            }
            fn field_to_id(&self, field: &str) -> Option<u16> {
                self.get_ts_language()
                    .field_id_for_name(field)
                    .map(|id| id.get())
            }
            fn build_pattern(&self, builder: &PatternBuilder) -> Result<Pattern, PatternError> {
                builder.build(|src| StrDoc::try_new(src, *self))
            }
        }

        impl LanguageExt for $name {
            fn get_ts_language(&self) -> TSLanguage {
                $grammar.into()
            }
        }
    };
}

language!(JavaScript, tree_sitter_javascript::LANGUAGE);
language!(TypeScript, tree_sitter_typescript::LANGUAGE_TYPESCRIPT);
language!(Python, tree_sitter_python::LANGUAGE);
language!(Bash, tree_sitter_bash::LANGUAGE);
