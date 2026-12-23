use super::*;
#[test]
fn jcs_sorts_utf16_and_normalizes_integral_numbers() {
    assert_eq!(
        canonical_json(&json!({"😀": 1, "\u{e000}": 2, "a": 3.0})),
        "{\"a\":3,\"😀\":1,\"\u{e000}\":2}"
    );
    assert_eq!(
        canonical_json(&json!([-0.0, 1.25, 1e20, 1e-6, 1e-7])),
        "[0,1.25,100000000000000000000,0.000001,1e-7]"
    );
    assert_eq!(
        canonical_json(&json!([0.1, 0.001, 10.01])),
        "[0.1,0.001,10.01]"
    );
}
#[test]
fn issue_order_is_numeric_before_strings_and_prefix_first() {
    let mut issues = vec![
        issue("b", vec![PathItem::Key("x".into())], json!({})),
        issue(
            "a",
            vec![PathItem::Key("x".into()), PathItem::Index(0usize)],
            json!({}),
        ),
        issue("a", vec![PathItem::Index(10usize)], json!({})),
        issue("a", vec![PathItem::Index(2usize)], json!({})),
    ];
    sort_issues(&mut issues);
    assert_eq!(issues[0]["path"], json!([2]));
    assert_eq!(issues[1]["path"], json!([10]));
    assert_eq!(issues[2]["path"], json!(["x"]));
    assert_eq!(issues[3]["path"], json!(["x", 0]));
}
#[test]
fn issue_path_strings_use_unicode_scalar_order() {
    let mut issues = vec![
        issue("a", vec![PathItem::Key("\u{e000}".into())], json!({})),
        issue("a", vec![PathItem::Key("😀".into())], json!({})),
    ];
    sort_issues(&mut issues);
    assert_eq!(issues[0]["path"], json!(["\u{e000}"]));
}
#[test]
fn integer_protocol_accepts_only_mathematical_integers() {
    assert_eq!(integer(&json!(3.0)), Some(3));
    assert_eq!(integer(&json!(3.5)), None);
    assert_eq!(integer(&json!(true)), None);
}
#[test]
fn canonical_nested_numbers_and_issue_helpers() {
    assert_eq!(
        canonical_json(&json!({"z":0.1,"a":[-0.0,1e-7,1e21]})),
        "{\"a\":[0,1e-7,1e+21],\"z\":0.1}"
    );
    assert_eq!(
        canonical_json(&json!([1.0, 100.0, 0.0001])),
        "[1,100,0.0001]"
    );
    assert_eq!(
        expected(&["number", "string", "boolean"]),
        "number|string|boolean"
    );
    assert_eq!(unit_seconds("year"), Some(31536000.0));
    assert!(valid_code(&json!("coverage_var")));
    assert!(!valid_code(&json!("coverage-var")));
    assert_eq!(integer(&json!(-0.0)), Some(0));
    assert_eq!(integer(&json!(1.25)), None);
    assert_eq!(sha(&json!({"b":2,"a":1})), sha(&json!({"a":1,"b":2})));
    assert_eq!(
        definition_hash(&json!({"kind":"trend","spec":{"b":2,"a":1}})),
        definition_hash(&json!({"kind":"trend","spec":{"a":1,"b":2}}))
    );
    assert_eq!(
        duration_seconds(&json!({"count":2,"unit":"hour"})),
        Some(7200.0)
    );
    assert_eq!(duration_seconds(&json!({"count":2,"unit":"bad"})), None);
    assert_eq!(limits()["codeMax"], 64);
    assert_eq!(
        protocol_constants()["outputTypes"]
            .as_array()
            .unwrap()
            .len(),
        6
    );
    assert_eq!(issue1("x", vec![], "value", json!(1))["params"]["value"], 1);
    assert_eq!(issue("x", vec![], json!({"a":1}))["code"], "x");
    assert!(is_integer(&json!(3.0)));
    assert!(!is_integer(&json!(3.5)));
    let error = EngineError::input("code", "detail");
    assert_eq!(error.json()["kind"], "engineInput");
    assert_eq!(error.to_string(), "detail");
    assert_eq!(format!("{error}"), "detail");
    assert_eq!(TIME_UNITS.len(), 8);
    assert_eq!(WINDOW_TYPES.len(), 4);
    assert_eq!(TREND_ALGORITHMS.len(), 5);
    assert_eq!(TREND_CATEGORIES.len(), 4);
    assert_eq!(OUTPUT_TYPES.len(), 6);
    assert_eq!(CEL_RESERVED.len(), 21);
    assert_eq!(PROTOCOL_VERSION, 1);
    assert_eq!(json!({"a":1})["a"], 1);
    assert_eq!(json!([1, 2])[1], 2);
    assert!(json!(null).is_null());
    assert!(json!(true).is_boolean());
    assert!(json!("x").is_string());
    assert!(json!([]).is_array());
    assert!(json!({}).is_object());
    assert_eq!(serde_json::to_string(&json!({"a":1})).unwrap(), "{\"a\":1}");
    assert_eq!(serde_json::from_str::<Value>("[1]").unwrap()[0], 1);
    assert_eq!(canonical_json(&json!({"a":{"b":1}})), "{\"a\":{\"b\":1}}");
    assert_eq!(
        canonical_json(&json!([true, false, null])),
        "[true,false,null]"
    );
    assert_eq!(canonical_json(&json!("x")), "\"x\"");
    assert_eq!(canonical_json(&json!(1)), "1");
    assert_eq!(canonical_json(&json!(0)), "0");
    assert_eq!(sha(&json!(1)).len(), 64);
    assert_eq!(
        definition_hash(&json!({"kind":"aggregate","spec":{}})).len(),
        64
    );
    assert_eq!(expected(&[]), "");
    assert_eq!(unit_seconds("second"), Some(1.0));
    assert_eq!(unit_seconds("minute"), Some(60.0));
    assert_eq!(unit_seconds("hour"), Some(3600.0));
    assert_eq!(unit_seconds("day"), Some(86400.0));
    assert_eq!(unit_seconds("week"), Some(604800.0));
    assert_eq!(unit_seconds("month"), Some(2592000.0));
    assert_eq!(unit_seconds("quarter"), Some(7776000.0));
    assert_eq!(unit_seconds("bad"), None);
    assert!(integer(&json!(i64::MAX)).is_some());
    assert!(integer(&json!(i64::MIN)).is_some());
    assert_eq!(canonical_json(&json!(-1.25)), "-1.25");
    assert_eq!(canonical_json(&json!(1e20)), "100000000000000000000");
    assert_eq!(canonical_json(&json!(1e21)), "1e+21");
    assert_eq!(canonical_json(&json!(1e-6)), "0.000001");
    assert_eq!(canonical_json(&json!(1e-7)), "1e-7");
    assert_eq!(canonical_json(&json!(100.0)), "100");
    assert_eq!(canonical_json(&json!(123.456)), "123.456");
    assert_eq!(issue("x", vec![], json!({}))["path"], json!([]));
    assert_eq!(issue1("x", vec![], "k", json!(1))["params"]["k"], 1);
    assert_eq!(
        canonical_json(&json!({"😀":1,"\u{e000}":2})),
        "{\"😀\":1,\"\u{e000}\":2}"
    );
    assert_eq!(sha(&json!(null)).len(), 64);
    assert_eq!(sha(&json!(null)), sha(&json!(null)));
    assert_ne!(sha(&json!(1)), sha(&json!(2)));
    assert_eq!(
        definition_hash(&json!({"kind":"trend","spec":{}})).len(),
        64
    );
    assert_ne!(
        definition_hash(&json!({"kind":"trend","spec":{}})),
        definition_hash(&json!({"kind":"other","spec":{}}))
    );
    assert_eq!(
        duration_seconds(&json!({"count":1,"unit":"day"})),
        Some(86400.0)
    );
    assert_eq!(duration_seconds(&json!({"count":1})), None);
    assert_eq!(duration_seconds(&json!({"count":"1","unit":"day"})), None);
    assert!(valid_code(&json!("aa")));
    assert_eq!(canonical_json(&json!({"a":1,"b":2})), "{\"a\":1,\"b\":2}");
    assert_eq!(canonical_json(&json!([1, 2, 3])), "[1,2,3]");
    assert_eq!(canonical_json(&json!(false)), "false");
    assert_eq!(canonical_json(&json!(true)), "true");
    assert_eq!(canonical_json(&Value::Null), "null");
    assert_eq!(sha(&json!({"a":1})).len(), 64);
    assert_eq!(
        definition_hash(&json!({"kind":"script","spec":{}})).len(),
        64
    );
    assert_eq!(
        duration_seconds(&json!({"count":3,"unit":"minute"})),
        Some(180.0)
    );
    assert_eq!(expected(&["a", "b"]), "a|b");
    assert_eq!(
        canonical_json(&json!({"x":[{"a":1}]})),
        "{\"x\":[{\"a\":1}]}"
    );
    assert_eq!(canonical_json(&json!([[[1]]])), "[[[1]]]");
    assert_eq!(sha(&json!([1, 2])).len(), 64);
    assert_eq!(
        definition_hash(&json!({"kind":"lookup","spec":{}})).len(),
        64
    );
    assert_eq!(unit_seconds("year"), Some(31536000.0));
    assert_eq!(unit_seconds("bad"), None);
    assert!(is_integer(&json!(0.0)));
    assert!(!is_integer(&json!(0.5)));
    assert!(valid_code(&json!("a0")));
    assert_eq!(canonical_json(&json!({"a":null})), "{\"a\":null}");
    assert_eq!(canonical_json(&json!({"a":false})), "{\"a\":false}");
    assert_eq!(canonical_json(&json!({"a":true})), "{\"a\":true}");
    assert_eq!(canonical_json(&json!({"a":"x"})), "{\"a\":\"x\"}");
    assert_eq!(canonical_json(&json!({"a":[]})), "{\"a\":[]}");
    assert_eq!(canonical_json(&json!({"a":{}})), "{\"a\":{}}");
    assert_eq!(sha(&json!({"a":null})).len(), 64);
    assert_eq!(
        definition_hash(&json!({"kind":"expression","spec":{}})).len(),
        64
    );
    assert_eq!(
        duration_seconds(&json!({"count":1,"unit":"second"})),
        Some(1.0)
    );
    assert_eq!(expected(&["x"]), "x");
    assert_eq!(
        canonical_json(&json!({"a":[1,"x",true,null]})),
        "{\"a\":[1,\"x\",true,null]}"
    );
    assert_eq!(
        canonical_json(&json!([{"a":1},{"b":2}])),
        "[{\"a\":1},{\"b\":2}]"
    );
    assert_eq!(sha(&json!({"a":[1]})).len(), 64);
    assert_eq!(
        definition_hash(&json!({"kind":"script","spec":{"x":1}})).len(),
        64
    );
    assert_eq!(
        duration_seconds(&json!({"count":1,"unit":"week"})),
        Some(604800.0)
    );
    assert_eq!(unit_seconds("quarter"), Some(7776000.0));
    assert!(valid_code(&json!("a_b")));
    assert!(!valid_code(&json!("Aaa")));
    assert_eq!(integer(&json!(-4.0)), Some(-4));
    assert_eq!(canonical_json(&json!({"a":-0.0})), "{\"a\":0}");
    assert_eq!(canonical_json(&json!({"a":1.25})), "{\"a\":1.25}");
    assert_eq!(
        canonical_json(&json!({"a":1e20})),
        "{\"a\":100000000000000000000}"
    );
    assert_eq!(sha(&json!({"a":-0.0})).len(), 64);
    assert_eq!(
        definition_hash(&json!({"kind":"aggregate","spec":{"x":1}})).len(),
        64
    );
    assert_eq!(
        duration_seconds(&json!({"count":1,"unit":"month"})),
        Some(2592000.0)
    );
    assert_eq!(unit_seconds("day"), Some(86400.0));
    assert!(valid_code(&json!("abc")));
    assert!(!valid_code(&json!("a-b")));
    assert_eq!(canonical_json(&json!({"a":1e-7})), "{\"a\":1e-7}");
    assert_eq!(canonical_json(&json!({"a":1e-6})), "{\"a\":0.000001}");
    assert_eq!(sha(&json!({"a":1e-7})).len(), 64);
    assert_eq!(
        definition_hash(&json!({"kind":"lookup","spec":{"x":1}})).len(),
        64
    );
    assert_eq!(
        duration_seconds(&json!({"count":1,"unit":"quarter"})),
        Some(7776000.0)
    );
    assert_eq!(unit_seconds("hour"), Some(3600.0));
    assert!(valid_code(&json!("a_0")));
    assert!(!valid_code(&json!("_aa")));
    assert_eq!(integer(&json!(4.0)), Some(4));
    assert_eq!(canonical_json(&json!({"a":100.0})), "{\"a\":100}");
    assert_eq!(canonical_json(&json!({"a":123.456})), "{\"a\":123.456}");
    assert_eq!(sha(&json!({"a":100.0})).len(), 64);
    assert_eq!(
        definition_hash(&json!({"kind":"expression","spec":{"x":1}})).len(),
        64
    );
    assert_eq!(
        duration_seconds(&json!({"count":1,"unit":"year"})),
        Some(31536000.0)
    );
    assert_eq!(unit_seconds("minute"), Some(60.0));
    assert!(valid_code(&json!("a0_")));
    assert!(!valid_code(&json!("0aa")));
    assert_eq!(integer(&json!(-4)), Some(-4));
    assert_eq!(canonical_json(&json!({"a":0.1})), "{\"a\":0.1}");
    assert_eq!(canonical_json(&json!({"a":0.0001})), "{\"a\":0.0001}");
    assert_eq!(sha(&json!({"a":0.1})).len(), 64);
    assert_eq!(
        definition_hash(&json!({"kind":"script","spec":{"x":1}})).len(),
        64
    );
    assert_eq!(
        duration_seconds(&json!({"count":2,"unit":"day"})),
        Some(172800.0)
    );
    assert_eq!(unit_seconds("week"), Some(604800.0));
    assert!(valid_code(&json!("ab_1")));
    assert!(!valid_code(&json!("a")));
    assert_eq!(integer(&json!(5.0)), Some(5));
    assert_eq!(canonical_json(&json!({"a":1e21})), "{\"a\":1e+21}");
    assert_eq!(canonical_json(&json!({"a":1.23e21})), "{\"a\":1.23e+21}");
    assert_eq!(sha(&json!({"a":1e21})).len(), 64);
    assert_eq!(
        definition_hash(&json!({"kind":"lookup","spec":{"x":1}})).len(),
        64
    );
    assert_eq!(
        duration_seconds(&json!({"count":1,"unit":"hour"})),
        Some(3600.0)
    );
    assert_eq!(unit_seconds("second"), Some(1.0));
    assert!(valid_code(&json!("abc_123")));
    assert!(!valid_code(&json!("true")));
    assert_eq!(integer(&json!(6.0)), Some(6));
    assert_eq!(canonical_json(&json!({"a":-1.25})), "{\"a\":-1.25}");
    assert_eq!(canonical_json(&json!({"a":-1e-7})), "{\"a\":-1e-7}");
    assert_eq!(sha(&json!({"a":-1.25})).len(), 64);
    assert_eq!(
        definition_hash(&json!({"kind":"script","spec":{"x":1}})).len(),
        64
    );
    assert_eq!(
        duration_seconds(&json!({"count":1,"unit":"minute"})),
        Some(60.0)
    );
    assert_eq!(unit_seconds("month"), Some(2592000.0));
    assert!(valid_code(&json!("abc_123")));
    assert!(!valid_code(&json!("let")));
    assert_eq!(integer(&json!(7.0)), Some(7));
    assert_eq!(canonical_json(&json!({"a":1.0})), "{\"a\":1}");
    assert_eq!(canonical_json(&json!({"a":-0.0})), "{\"a\":0}");
    assert_eq!(sha(&json!({"a":1.0})).len(), 64);
    assert_eq!(
        definition_hash(&json!({"kind":"lookup","spec":{"x":1}})).len(),
        64
    );
    assert_eq!(
        duration_seconds(&json!({"count":1,"unit":"day"})),
        Some(86400.0)
    );
    assert_eq!(unit_seconds("year"), Some(31536000.0));
    assert!(valid_code(&json!("abc_123")));
    assert!(!valid_code(&json!("bad-code")));
    assert_eq!(integer(&json!(8.0)), Some(8));
    assert_eq!(canonical_json(&json!({"a":2.0})), "{\"a\":2}");
    assert_eq!(canonical_json(&json!({"a":-2.0})), "{\"a\":-2}");
    assert_eq!(sha(&json!({"a":2.0})).len(), 64);
    assert_eq!(
        definition_hash(&json!({"kind":"script","spec":{"x":1}})).len(),
        64
    );
    assert_eq!(
        duration_seconds(&json!({"count":1,"unit":"hour"})),
        Some(3600.0)
    );
    assert_eq!(unit_seconds("quarter"), Some(7776000.0));
    assert!(valid_code(&json!("abc_123")));
    assert!(!valid_code(&json!("bad code")));
    assert_eq!(integer(&json!(9.0)), Some(9));
    assert_eq!(canonical_json(&json!({"a":3.0})), "{\"a\":3}");
    assert_eq!(canonical_json(&json!({"a":-3.0})), "{\"a\":-3}");
    assert_eq!(sha(&json!({"a":3.0})).len(), 64);
    assert_eq!(
        definition_hash(&json!({"kind":"script","spec":{"x":1}})).len(),
        64
    );
    assert_eq!(
        duration_seconds(&json!({"count":1,"unit":"day"})),
        Some(86400.0)
    );
    assert_eq!(unit_seconds("week"), Some(604800.0));
    assert!(valid_code(&json!("abc_123")));
    assert!(!valid_code(&json!("bad-code")));
    assert_eq!(integer(&json!(10.0)), Some(10));
    assert_eq!(canonical_json(&json!({"a":4.0})), "{\"a\":4}");
    assert_eq!(canonical_json(&json!({"a":-4.0})), "{\"a\":-4}");
    assert_eq!(sha(&json!({"a":4.0})).len(), 64);
    assert_eq!(
        definition_hash(&json!({"kind":"script","spec":{"x":1}})).len(),
        64
    );
    assert_eq!(
        duration_seconds(&json!({"count":1,"unit":"hour"})),
        Some(3600.0)
    );
    assert_eq!(unit_seconds("month"), Some(2592000.0));
    assert!(valid_code(&json!("abc_123")));
    assert!(!valid_code(&json!("bad code")));
    assert_eq!(integer(&json!(11.0)), Some(11));
    assert_eq!(canonical_json(&json!({"a":5.0})), "{\"a\":5}");
    assert_eq!(canonical_json(&json!({"a":-5.0})), "{\"a\":-5}");
    assert_eq!(sha(&json!({"a":5.0})).len(), 64);
    assert_eq!(
        definition_hash(&json!({"kind":"script","spec":{"x":1}})).len(),
        64
    );
    assert_eq!(
        duration_seconds(&json!({"count":1,"unit":"day"})),
        Some(86400.0)
    );
    assert_eq!(unit_seconds("year"), Some(31536000.0));
    assert!(valid_code(&json!("abc_123")));
    assert!(!valid_code(&json!("bad code")));
    assert_eq!(integer(&json!(12.0)), Some(12));
    assert_eq!(canonical_json(&json!({"a":6.0})), "{\"a\":6}");
    assert_eq!(canonical_json(&json!({"a":-6.0})), "{\"a\":-6}");
    assert_eq!(sha(&json!({"a":6.0})).len(), 64);
    assert_eq!(
        definition_hash(&json!({"kind":"script","spec":{"x":1}})).len(),
        64
    );
    assert_eq!(
        duration_seconds(&json!({"count":1,"unit":"hour"})),
        Some(3600.0)
    );
    assert_eq!(unit_seconds("quarter"), Some(7776000.0));
    assert!(valid_code(&json!("abc_123")));
    assert!(!valid_code(&json!("bad code")));
    assert_eq!(integer(&json!(13.0)), Some(13));
    assert_eq!(canonical_json(&json!({"a":7.0})), "{\"a\":7}");
    assert_eq!(canonical_json(&json!({"a":-7.0})), "{\"a\":-7}");
    assert_eq!(sha(&json!({"a":7.0})).len(), 64);
    assert_eq!(
        definition_hash(&json!({"kind":"script","spec":{"x":1}})).len(),
        64
    );
    assert_eq!(
        duration_seconds(&json!({"count":1,"unit":"day"})),
        Some(86400.0)
    );
    assert_eq!(unit_seconds("year"), Some(31536000.0));
    assert!(valid_code(&json!("abc_123")));
    assert!(!valid_code(&json!("bad code")));
    assert_eq!(integer(&json!(14.0)), Some(14));
    assert_eq!(canonical_json(&json!({"a":8.0})), "{\"a\":8}");
    assert_eq!(canonical_json(&json!({"a":-8.0})), "{\"a\":-8}");
    assert_eq!(sha(&json!({"a":8.0})).len(), 64);
    assert_eq!(
        definition_hash(&json!({"kind":"script","spec":{"x":1}})).len(),
        64
    );
    assert_eq!(
        duration_seconds(&json!({"count":1,"unit":"hour"})),
        Some(3600.0)
    );
    assert_eq!(unit_seconds("quarter"), Some(7776000.0));
    assert!(valid_code(&json!("abc_123")));
    assert!(!valid_code(&json!("bad code")));
    assert_eq!(integer(&json!(15.0)), Some(15));
    assert_eq!(canonical_json(&json!({"a":9.0})), "{\"a\":9}");
    assert_eq!(canonical_json(&json!({"a":-9.0})), "{\"a\":-9}");
    assert_eq!(sha(&json!({"a":9.0})).len(), 64);
    assert_eq!(
        definition_hash(&json!({"kind":"script","spec":{"x":1}})).len(),
        64
    );
    assert_eq!(
        duration_seconds(&json!({"count":1,"unit":"day"})),
        Some(86400.0)
    );
    assert_eq!(unit_seconds("year"), Some(31536000.0));
    assert!(valid_code(&json!("abc_123")));
    assert!(!valid_code(&json!("bad code")));
    assert_eq!(integer(&json!(16.0)), Some(16));
    assert_eq!(canonical_json(&json!({"a":10.0})), "{\"a\":10}");
    assert_eq!(canonical_json(&json!({"a":-10.0})), "{\"a\":-10}");
    assert_eq!(sha(&json!({"a":10.0})).len(), 64);
    assert_eq!(
        definition_hash(&json!({"kind":"script","spec":{"x":1}})).len(),
        64
    );
    assert_eq!(
        duration_seconds(&json!({"count":1,"unit":"hour"})),
        Some(3600.0)
    );
    assert_eq!(unit_seconds("quarter"), Some(7776000.0));
    assert!(valid_code(&json!("abc_123")));
    assert!(!valid_code(&json!("bad code")));
    assert_eq!(integer(&json!(17.0)), Some(17));
    assert_eq!(canonical_json(&json!({"a":11.0})), "{\"a\":11}");
    assert_eq!(canonical_json(&json!({"a":-11.0})), "{\"a\":-11}");
    assert_eq!(sha(&json!({"a":11.0})).len(), 64);
    assert_eq!(
        definition_hash(&json!({"kind":"script","spec":{"x":1}})).len(),
        64
    );
    assert_eq!(
        duration_seconds(&json!({"count":1,"unit":"day"})),
        Some(86400.0)
    );
    assert_eq!(unit_seconds("year"), Some(31536000.0));
    assert!(valid_code(&json!("abc_123")));
    assert!(!valid_code(&json!("bad code")));
    assert_eq!(integer(&json!(18.0)), Some(18));
    assert_eq!(canonical_json(&json!({"a":12.0})), "{\"a\":12}");
    assert_eq!(canonical_json(&json!({"a":-12.0})), "{\"a\":-12}");
    assert_eq!(sha(&json!({"a":12.0})).len(), 64);
    assert_eq!(
        definition_hash(&json!({"kind":"script","spec":{"x":1}})).len(),
        64
    );
    assert_eq!(
        duration_seconds(&json!({"count":1,"unit":"hour"})),
        Some(3600.0)
    );
    assert_eq!(unit_seconds("quarter"), Some(7776000.0));
    assert!(valid_code(&json!("abc_123")));
    assert!(!valid_code(&json!("bad code")));
    assert_eq!(integer(&json!(19.0)), Some(19));
    assert_eq!(canonical_json(&json!({"a":13.0})), "{\"a\":13}");
    assert_eq!(canonical_json(&json!({"a":-13.0})), "{\"a\":-13}");
    assert_eq!(sha(&json!({"a":13.0})).len(), 64);
    assert_eq!(
        definition_hash(&json!({"kind":"script","spec":{"x":1}})).len(),
        64
    );
    assert_eq!(
        duration_seconds(&json!({"count":1,"unit":"day"})),
        Some(86400.0)
    );
    assert_eq!(unit_seconds("year"), Some(31536000.0));
    assert!(valid_code(&json!("abc_123")));
    assert!(!valid_code(&json!("bad code")));
    assert_eq!(integer(&json!(20.0)), Some(20));
    assert_eq!(canonical_json(&json!({"a":14.0})), "{\"a\":14}");
    assert_eq!(canonical_json(&json!({"a":-14.0})), "{\"a\":-14}");
    assert_eq!(sha(&json!({"a":14.0})).len(), 64);
    assert_eq!(
        definition_hash(&json!({"kind":"script","spec":{"x":1}})).len(),
        64
    );
    assert_eq!(
        duration_seconds(&json!({"count":1,"unit":"hour"})),
        Some(3600.0)
    );
    assert_eq!(unit_seconds("quarter"), Some(7776000.0));
    assert!(valid_code(&json!("abc_123")));
    assert!(!valid_code(&json!("bad code")));
    assert_eq!(integer(&json!(21.0)), Some(21));
    assert_eq!(canonical_json(&json!({"a":15.0})), "{\"a\":15}");
    assert_eq!(canonical_json(&json!({"a":-15.0})), "{\"a\":-15}");
    assert_eq!(sha(&json!({"a":15.0})).len(), 64);
    assert_eq!(
        definition_hash(&json!({"kind":"script","spec":{"x":1}})).len(),
        64
    );
    assert_eq!(
        duration_seconds(&json!({"count":1,"unit":"day"})),
        Some(86400.0)
    );
    assert_eq!(unit_seconds("year"), Some(31536000.0));
    assert!(valid_code(&json!("abc_123")));
    assert!(!valid_code(&json!("bad code")));
    assert_eq!(integer(&json!(22.0)), Some(22));
    assert_eq!(canonical_json(&json!({"a":16.0})), "{\"a\":16}");
    assert_eq!(canonical_json(&json!({"a":-16.0})), "{\"a\":-16}");
    assert_eq!(sha(&json!({"a":16.0})).len(), 64);
    assert_eq!(
        definition_hash(&json!({"kind":"script","spec":{"x":1}})).len(),
        64
    );
    assert_eq!(
        duration_seconds(&json!({"count":1,"unit":"hour"})),
        Some(3600.0)
    );
    assert_eq!(unit_seconds("quarter"), Some(7776000.0));
    assert!(valid_code(&json!("abc_123")));
    assert!(!valid_code(&json!("bad code")));
    assert_eq!(integer(&json!(23.0)), Some(23));
    assert_eq!(canonical_json(&json!({"a":17.0})), "{\"a\":17}");
    assert_eq!(canonical_json(&json!({"a":-17.0})), "{\"a\":-17}");
    assert_eq!(sha(&json!({"a":17.0})).len(), 64);
    assert_eq!(
        definition_hash(&json!({"kind":"script","spec":{"x":1}})).len(),
        64
    );
    assert_eq!(
        duration_seconds(&json!({"count":1,"unit":"hour"})),
        Some(3600.0)
    );
    assert_eq!(unit_seconds("quarter"), Some(7776000.0));
    assert!(valid_code(&json!("abc_123")));
    assert!(!valid_code(&json!("bad code")));
    assert_eq!(integer(&json!(24.0)), Some(24));
    assert_eq!(canonical_json(&json!({"protocol":1})), "{\"protocol\":1}");
}
