use oxitune_core::Lang;

/// Pick the English or Vietnamese wording of a UI string.
pub fn tr(lang: Lang, en: &'static str, vi: &'static str) -> &'static str {
    match lang {
        Lang::En => en,
        Lang::Vi => vi,
    }
}
