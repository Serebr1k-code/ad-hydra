use super::*;
use hydra_domain::{InspectionSpec, RuleDirection};

fn packet_rule(pattern: &str) -> Rule {
    Rule {
        id: "drop".into(),
        service_id: "svc".into(),
        additional_service_ids: vec![],
        name: "drop".into(),
        description: String::new(),
        enabled: true,
        mode: Mode::Enforce,
        priority: 1,
        expression: Expression::Predicate {
            field: "raw.bytes".into(),
            op: Comparison::Regex,
            value: FieldValue::String(pattern.into()),
        },
        action: Action::DropPacket,
        backend: "userspace".into(),
        expires_at_ms: None,
        filter_type: FilterType::Regex,
        inspection: Some(InspectionSpec {
            version: 1,
            scope: InspectionScope::PacketPayload,
            direction: InspectionDirection::ClientToServer,
            on_incomplete: InspectionFallback::Allow,
            on_error: InspectionFallback::Allow,
            window_bytes: None,
        }),
    }
}

#[test]
fn each_byte_at_each_position_agrees_with_the_packet_engine() {
    for (pattern, example) in [
        ("GET /admin", b"GET /admin".as_slice()),
        ("[a-c0-9]x", b"0x"),
        ("(?i)g", b"G"),
        ("A|B", b"B"),
        ("(A)(BC)", b"ABC"),
        ("(?:[a-c]x){3}", b"axcxax"),
        ("(A{2}){2}", b"AAAA"),
        ("A{0}B", b"B"),
        (r"\xff\x00", b"\xff\0"),
        (r"[\x80-\xff]z", b"\x80z"),
        ("é", "é".as_bytes()),
        ("deny[0-9]{3}", b"deny123"),
        ("[A-Z0-9]{31}=", b"ABCDEFGHIJKLMNOPQRSTUVWXYZ12345="),
    ] {
        let snapshot = compile_one(packet_rule(pattern));
        let sets = snapshot.ingress_drop_pattern("svc").unwrap();
        assert_eq!(sets.len(), example.len(), "{pattern}");
        for (i, set) in sets.iter().enumerate() {
            for byte in 0..=u8::MAX {
                let mut payload = example.to_vec();
                payload[i] = byte;
                let fields = fields_with(&[
                    ("direction", FieldValue::String("client_to_server".into())),
                    ("raw.bytes", FieldValue::Bytes(payload)),
                ]);
                let action = snapshot.evaluate_packet(&context(&fields)).action;
                assert_eq!(
                    set[usize::from(byte / 64)] & (1 << (byte % 64)) != 0,
                    action == Some(Action::DropPacket),
                    "{pattern} at {i} with {byte:#x}"
                );
            }
        }
    }
}

#[test]
fn incomplete_or_unrepresentable_shapes_never_publish_a_prefix() {
    for pattern in [
        "",
        "AB|CD",
        "A+",
        "A?",
        "A{2,4}",
        "^AB",
        "AB$",
        r"\bAB",
        r"\w",
        ".",
        "[^A]",
        r"\W",
        r"\S",
        "A{33}",
        "(?:ABC){11}",
        "(A{0}){5}B",
    ] {
        assert!(
            compile_one(packet_rule(pattern))
                .ingress_drop_pattern("svc")
                .is_none(),
            "{pattern}"
        );
    }
}

#[test]
fn lowering_a_maximum_length_binary_regex_stays_bounded() {
    let pattern = format!(r"\xff{}", "x".repeat(MAX_PATTERN_BYTES - 4));
    let snapshot = compile_one(packet_rule(&pattern));
    assert!(snapshot.ingress_drop_pattern("svc").is_none());
}

#[test]
fn literal_limits_and_expression_wrappers_preserve_the_whole_predicate() {
    let mut rule = packet_rule("SC");
    let eligible = |r: &Rule| compile_one(r.clone()).ingress_drop_pattern("svc").is_some();
    let simple = rule.expression.clone();
    rule.expression = Expression::Scoped {
        direction: RuleDirection::ClientToServer,
        scoped: Box::new(Expression::All {
            all: vec![simple.clone()],
        }),
    };
    assert!(eligible(&rule));
    rule.expression = Expression::Not {
        not: Box::new(simple.clone()),
    };
    assert!(!eligible(&rule));
    rule.expression = Expression::All {
        all: vec![simple.clone(), simple],
    };
    assert!(!eligible(&rule));
    for width in [0, 1, 32, 33] {
        rule.expression = Expression::Predicate {
            field: "raw.bytes".into(),
            op: Comparison::Contains,
            value: FieldValue::Bytes(vec![255; width]),
        };
        assert_eq!(eligible(&rule), (1..=32).contains(&width));
    }
}

#[test]
fn only_the_leading_packet_rule_can_publish() {
    let mut earlier = packet_rule("A+");
    earlier.id = "a".into();
    let eligible = |r: &Rule| {
        CompiledSnapshot::compile(
            RuleSnapshot {
                revision: 1,
                rules: vec![packet_rule("B"), r.clone()],
            },
            &[inline_service()],
        )
        .unwrap()
        .ingress_drop_pattern("svc")
        .is_some()
    };
    assert!(!eligible(&earlier)); // ID breaks the priority tie
    earlier.enabled = false;
    assert!(eligible(&earlier));
    earlier.enabled = true;
    earlier.priority = 2;
    earlier.filter_type = FilterType::Python;
    assert!(!eligible(&earlier));
    earlier.mode = Mode::Shadow;
    earlier.action = Action::Alert;
    let spec = earlier.inspection.as_mut().unwrap();
    spec.scope = InspectionScope::StreamWindow;
    spec.window_bytes = Some(4096);
    assert!(eligible(&earlier));
}

#[test]
fn regex_needs_an_ingress_packet_binding() {
    let rule = packet_rule("A");
    let eligible = |r| compile_one(r).ingress_drop_pattern("svc").is_some();
    let mut outbound = rule.clone();
    outbound.inspection.as_mut().unwrap().direction = InspectionDirection::ServerToClient;
    assert!(!eligible(outbound));
    let mut datagram = rule.clone();
    datagram.inspection.as_mut().unwrap().scope = InspectionScope::Datagram;
    assert!(!eligible(datagram));
    assert!(!eligible(Rule {
        inspection: None,
        ..rule.clone()
    }));
    assert!(!eligible(Rule {
        mode: Mode::Shadow,
        ..rule.clone()
    }));
    assert!(!eligible(Rule {
        action: Action::Allow,
        ..rule.clone()
    }));
    assert!(!eligible(Rule {
        expires_at_ms: Some(1),
        ..rule
    }));
}
