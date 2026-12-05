use glory_render::*;
#[test]
fn exact_selection_requires_live_value_revision_ordered_ranges_and_a_real_input() {
    let id = NodeIds::new(RuntimeId::new()).allocate();
    let node = Descriptor::new(Props::Input(InputProps {
        value: "000001".into(),
        revision: 7,
        ..Default::default()
    }));
    for direction in [
        SelectionDirection::None,
        SelectionDirection::Forward,
        SelectionDirection::Backward,
    ] {
        Action::SelectText {
            node: id,
            revision: 7,
            selection: TextSelection {
                start: 1,
                end: 5,
                direction,
            },
        }
        .validate_target(&node)
        .unwrap();
    }
    for (start, end) in [(5, 1), (0, 7), (usize::MAX, usize::MAX)] {
        assert!(
            Action::SelectText {
                node: id,
                revision: 7,
                selection: TextSelection {
                    start,
                    end,
                    ..Default::default()
                }
            }
            .validate_target(&node)
            .is_err()
        );
    }
    for revision in [0, 6, 8, u64::MAX] {
        assert!(matches!(
            Action::SelectText {
                node: id,
                revision,
                selection: TextSelection::default()
            }
            .validate_target(&node),
            Err(Error::InputRevision { .. })
        ));
    }
    assert!(
        Action::SelectText {
            node: id,
            revision: 7,
            selection: TextSelection::default()
        }
        .validate_target(&Descriptor::new(Props::View))
        .is_err()
    );
    for value in ["🙂", "e\u{301}", "中"] {
        let node = Descriptor::new(Props::Input(InputProps {
            value: value.into(),
            ..Default::default()
        }));
        assert!(
            Action::SelectText {
                node: id,
                revision: 0,
                selection: TextSelection::default()
            }
            .validate_target(&node)
            .is_ok()
        );
    }
}

#[test]
fn unicode_selection_converts_utf16_without_splitting_surrogates_or_allocating_a_buffer() {
    for (text, start, end, bytes) in [
        ("", 0, 0, 0..0),
        ("A中😀Z", 1, 4, 1..8),
        ("A中😀Z", 4, 4, 8..8),
        ("A中😀Z", 0, 5, 0..9),
        ("e\u{301}", 1, 2, 1..3),
        ("👩\u{200d}💻", 0, 5, 0..11),
        ("אב", 1, 2, 2..4),
    ] {
        assert_eq!(
            TextSelection {
                start,
                end,
                ..Default::default()
            }
            .byte_range(text)
            .unwrap(),
            bytes
        );
    }
    for (start, end) in [
        (3, 3),
        (1, 3),
        (3, 4),
        (4, 1),
        (0, 6),
        (usize::MAX, usize::MAX),
    ] {
        assert!(
            TextSelection {
                start,
                end,
                ..Default::default()
            }
            .byte_range("A中😀Z")
            .is_err(),
            "{start}..{end}"
        );
    }
}

#[test]
fn single_line_selection_remaps_stripped_line_breaks_without_losing_surrogate_checks() {
    for (raw, start, end, expected_start, expected_end) in [
        ("hello\nworld", 11, 11, 10, 10),
        ("ab\r\ncd", 2, 5, 2, 3),
        ("A😀\n\0B", 0, 6, 0, 5),
        ("A😀\r\nB", 4, 6, 3, 4),
        ("plain", 1, 4, 1, 4),
    ] {
        let normalized = normalize_text(raw, false);
        let remapped = TextSelection {
            start,
            end,
            direction: SelectionDirection::Backward,
        }
        .remap_single_line(raw)
        .unwrap();
        assert_eq!(
            (remapped.start, remapped.end),
            (expected_start, expected_end)
        );
        assert_eq!(remapped.direction, SelectionDirection::Backward);
        remapped
            .validate(normalized.encode_utf16().count())
            .unwrap();
        remapped.byte_range(&normalized).unwrap();
    }

    for (start, end) in [(2, 2), (0, 7), (4, 2)] {
        assert!(
            TextSelection {
                start,
                end,
                ..Default::default()
            }
            .remap_single_line("A😀\nB")
            .is_err()
        );
    }
}
