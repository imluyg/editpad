//! M2/I2：自动形态下，显式宽度作为无文档证据时的缩进兜底。
//!
//! I1 的 `indent_unit_with` 在自动档回落到写死的 4 列；I2 把「兜底一档」
//! 接到同一份显式宽度上，同时保留「文档有证据时自动沿用文档步长」的旧口径。

use editpad_core::indent::{indent_unit_with, IndentUnit};
use editpad_core::settings::TabBehavior;

#[test]
fn i2_auto_shape_uses_explicit_width_as_fallback_but_keeps_document_inference() {
    for width in [1usize, 2, 3, 4, 5, 8, 16] {
        assert_eq!(
            indent_unit_with("", ["def f():", "pass"], TabBehavior::Auto, width),
            IndentUnit::Spaces(width),
            "自动形态且文档没有缩进证据时，兜底一档必须取显式宽度 {width}"
        );
        assert_eq!(
            indent_unit_with("", ["def f():", "  pass"], TabBehavior::Auto, width),
            IndentUnit::Spaces(2),
            "文档自己给出 2 列证据时，自动形态仍跟随文档（不被显式宽度 {width} 抢走）"
        );
        assert_eq!(
            indent_unit_with("\t", ["\tpass"], TabBehavior::Auto, width),
            IndentUnit::Tab,
            "当前行以制表符起头时，自动形态仍沿用制表符（显式宽度 {width}）"
        );
        assert_eq!(
            indent_unit_with("", ["plain"], TabBehavior::Spaces, width),
            IndentUnit::Spaces(width),
            "显式空格形态始终取生效宽度 {width}"
        );
        assert_eq!(
            indent_unit_with("  ", ["  x"], TabBehavior::Tabs, width),
            IndentUnit::Tab,
            "显式制表符形态压过文档推断（宽度 {width} 不把形态改成空格）"
        );
    }
}
