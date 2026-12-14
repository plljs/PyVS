use poem_tui::PromptInputStateV2;

#[test]
fn pasted_content_references_survive_submission_in_both_languages() {
    for locale in [poem_i18n::Locale::En, poem_i18n::Locale::Zh] {
        let _locale = poem_i18n::scoped_language(locale);
        let mut input = PromptInputStateV2::new(true);
        input.paste("one\ntwo\nthree\nfour").unwrap();
        assert_eq!(input.input.text, "[Pasted text #1 +3 lines]");
        assert_eq!(
            input.expand_pasted_text_refs(&input.input.text),
            "one\ntwo\nthree\nfour"
        );
        input.paste_image("YWJj", Some("image/png"), None, None);
        let prompt = input.input.text.clone();
        input.prune_unreferenced_images(&prompt);
        assert_eq!(input.pasted_images.len(), 1);
        assert_eq!(input.pasted_images[0].id, 2);
        assert_eq!(input.pasted_images[0].content, "YWJj");
    }
}
