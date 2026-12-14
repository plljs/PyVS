//! PoemAI Vim 模式。
//!
//! 提供完整的 vim normal/insert 模式、运动、操作符、文本对象、查找、
//! 点重复、寄存器和状态机。

pub mod motions;
pub mod operators;
pub mod text_objects;
pub mod types;

pub use motions::{
    find_char, is_inclusive_motion, is_linewise_motion, motion_b, motion_caret, motion_dollar,
    motion_e, motion_g, motion_gg, motion_go_to_line, motion_h, motion_j, motion_k, motion_l,
    motion_w, resolve_motion,
};
pub use operators::{
    OperatorContext, OperatorOutput, execute_indent, execute_join, execute_line_op,
    execute_open_line, execute_operator_find, execute_operator_g, execute_operator_gg,
    execute_operator_motion, execute_operator_text_obj, execute_paste, execute_replace,
    execute_toggle_case, execute_x,
};
pub use text_objects::find_text_object;
pub use types::*;

#[cfg(test)]
mod integration_tests {
    use super::*;

    #[test]
    fn bracket_objects_use_byte_offsets_with_unicode_and_nested_pairs() {
        for (text, needle, expected) in [
            ("你好(a)(b)", "b", "b"),
            ("你(a)(b)", "a", "a"),
            ("🙂(甲(乙)丙)", "乙", "乙"),
            ("🙂(甲(乙)丙)", "丙", "甲(乙)丙"),
            ("你(a)(b)", ")", "a"),
        ] {
            let offset = text.find(needle).unwrap();
            let range = find_text_object(text, offset, '(', true).unwrap();
            assert_eq!(&text[range.start..range.end], expected);
            let output = execute_operator_text_obj(
                Operator::Delete,
                TextObjScope::Inner,
                '(',
                1,
                &OperatorContext { text, offset },
            )
            .unwrap();
            assert_eq!(output.register_content, expected);
            assert!(output.text.is_char_boundary(output.offset));
        }
        assert!(find_text_object("你好(a)", 1, '(', true).is_none());
        assert!(find_text_object("你好(a)", 100, '(', true).is_none());
        assert!(find_text_object("你好(a)", "你好(a)".len(), '(', true).is_none());
    }

    #[test]
    fn vertical_motions_preserve_character_columns_and_utf8_boundaries() {
        assert_eq!(motion_j("ab\n🙂x", 1), 7);
        assert_eq!(motion_k("🙂x\nab", 7), 4);
        assert_eq!(motion_j("你a\n🙂", 3), 5);
        assert_eq!(motion_j("abc\n\nx", 2), 4);
        for text in ["ab\n🙂x", "🙂x\nab", "你好吗\na\n\n🙂x", "\n", ""] {
            for offset in text
                .char_indices()
                .map(|(pos, _)| pos)
                .chain(std::iter::once(text.len()))
            {
                for motion in ["j", "k", "e"] {
                    let target = resolve_motion(motion, text, offset, 3);
                    assert!(
                        text.is_char_boundary(target),
                        "{text:?} {offset} {motion} -> {target}"
                    );
                }
            }
        }
    }

    #[test]
    fn unicode_end_motion_and_inclusive_operators_keep_whole_characters() {
        assert_eq!(motion_e("a你", 0), 1);
        assert_eq!(motion_e("a你", 1), 1);
        assert_eq!(motion_e("🙂", 0), 0);
        for text in ["a你", "你", "🙂", "你好 世界"] {
            for (op, motion) in [
                (Operator::Delete, "e"),
                (Operator::Yank, "e"),
                (Operator::Change, "w"),
            ] {
                let output =
                    execute_operator_motion(op, motion, 1, &OperatorContext { text, offset: 0 })
                        .unwrap();
                let end = motion_e(text, 0);
                let expected_end = motion_l(text, end);
                assert_eq!(output.register_content, &text[..expected_end]);
                assert!(output.text.is_char_boundary(output.offset));
            }
        }
        let output = execute_operator_motion(
            Operator::Change,
            "w",
            2,
            &OperatorContext {
                text: "你好 世界 再见",
                offset: 0,
            },
        )
        .unwrap();
        assert_eq!(output.register_content, "你好 世界");
        assert_eq!(output.text, " 再见");
        let output = execute_operator_motion(
            Operator::Change,
            "w",
            1,
            &OperatorContext {
                text: "a 你好",
                offset: 0,
            },
        )
        .unwrap();
        assert_eq!(output.register_content, "a");
        assert_eq!(output.text, " 你好");
    }

    #[test]
    fn unicode_delete_and_paste_return_valid_normal_mode_cursors() {
        let output = execute_x(
            1,
            &OperatorContext {
                text: "你a",
                offset: 3,
            },
        )
        .unwrap();
        assert_eq!(output.text, "你");
        assert_eq!(output.offset, 0);
        let output = execute_paste(
            true,
            1,
            "🙂",
            false,
            &OperatorContext {
                text: "你",
                offset: 0,
            },
        )
        .unwrap();
        assert_eq!(output.text, "你🙂");
        assert_eq!(output.offset, 3);
    }

    #[test]
    fn full_workflow_delete_word_paste() {
        let text = "hello world foo";
        let ctx = OperatorContext { text, offset: 0 };

        // yank "hello "
        let yank = execute_operator_motion(Operator::Yank, "w", 1, &ctx).unwrap();
        assert_eq!(yank.register_content, "hello ");

        // delete "hello "
        let del = execute_operator_motion(Operator::Delete, "w", 1, &ctx).unwrap();
        assert_eq!(del.text, "world foo");

        // paste after "w" in "world" (offset 1 → "orld" starts at 2)
        let ctx2 = OperatorContext {
            text: &del.text,
            offset: 0,
        };
        let paste = execute_paste(true, 1, &yank.register_content, false, &ctx2).unwrap();
        assert!(paste.text.contains("hello"));
    }

    #[test]
    fn full_workflow_dd_paste() {
        let text = "aaa\nbbb\nccc";
        let ctx = OperatorContext { text, offset: 4 };

        // dd on "bbb"
        let del = execute_line_op(Operator::Delete, 1, &ctx).unwrap();
        assert_eq!(del.text, "aaa\nccc");
        assert_eq!(del.register_content, "bbb\n");

        // p (paste after line)
        let ctx2 = OperatorContext {
            text: &del.text,
            offset: 0,
        };
        let paste = execute_paste(true, 1, &del.register_content, true, &ctx2).unwrap();
        assert_eq!(paste.text, "aaa\nbbb\nccc");
    }

    #[test]
    fn motion_chain_w() {
        let text = "aaa bbb ccc ddd";
        assert_eq!(resolve_motion("w", text, 0, 3), 12);
    }

    #[test]
    fn operator_count() {
        let text = "aaa bbb ccc";
        let ctx = OperatorContext { text, offset: 0 };
        let result = execute_operator_motion(Operator::Delete, "w", 2, &ctx).unwrap();
        assert_eq!(result.text, "ccc");
    }
}
