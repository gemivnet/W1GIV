//! The resolver against what the TypeScript resolver answered for the same calls (expected values made by running it).

use w1giv_core::dxcc::{Cty, title_case};

#[test]
fn same_answers_as_typescript() {
    let v: serde_json::Value = serde_json::from_str(include_str!("dxcc_cases.json")).unwrap();
    let c = Cty::fallback();
    assert_eq!(c.size() as u64, v["n"].as_u64().unwrap());
    for case in v["out"].as_array().unwrap() {
        let call = case["call"].as_str().unwrap();
        let got = c
            .resolve(call)
            .map(|r| r.to_json())
            .unwrap_or(serde_json::Value::Null);
        assert_eq!(got, case["r"], "{call:?}");
    }
    for t in v["titles"].as_array().unwrap() {
        assert_eq!(title_case(t[0].as_str().unwrap()), t[1].as_str().unwrap());
    }
}
