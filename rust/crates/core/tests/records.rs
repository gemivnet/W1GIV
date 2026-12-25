//! The upload records and their hashes against what the TypeScript produced for the same rows (made by running it).

use w1giv_core::jsutil::{to_json, unhalf};
use w1giv_core::records::*;

fn entries(v: &serde_json::Value) -> Vec<(String, String)> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e[0].as_str().unwrap().to_string(),
                e[1].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

#[test]
fn same_records_and_hashes_as_typescript() {
    let cases: serde_json::Value =
        serde_json::from_str(include_str!("records_cases.json")).unwrap();
    for (i, c) in cases.as_array().unwrap().iter().enumerate() {
        let r = &c["row"];
        let row = Row {
            fields: r["fields"].as_str().unwrap(),
            defaults: r["defaults"].as_str().unwrap(),
            band: r["band"].as_str().unwrap(),
            mode: r["mode"].as_str().unwrap(),
            call: r["call"].as_str().unwrap(),
        };
        let card = (!c["card"].is_null()).then(|| Card {
            sent_at: c["card"]["sent_at"].as_str().map(String::from),
            rcvd_at: c["card"]["rcvd_at"].as_str().map(String::from),
        });
        let (lq, ld) = (r["lotw_qsl"].as_i64().unwrap(), r["lotw_qsl_date"].as_str());
        let q = qrz_fields(&row, "n0call").unwrap();
        assert_eq!(
            q.into_iter().collect::<Vec<_>>(),
            entries(&c["qrz"]),
            "qrz fields {i}"
        );
        let q = qrz_fields(&row, "n0call").unwrap();
        assert_eq!(qrz_adif(&q), c["qrzAdif"].as_str().unwrap(), "qrz adif {i}");
        assert_eq!(sha1_hex(&qrz_adif(&q)), c["qrzHash"].as_str().unwrap());
        let cl = clublog_fields(&row, lq, ld, "n0call", card.as_ref()).unwrap();
        assert_eq!(
            cl.clone().into_iter().collect::<Vec<_>>(),
            entries(&c["clublog"]),
            "clublog fields {i}"
        );
        assert_eq!(
            qrz_adif(&cl),
            c["clublogAdif"].as_str().unwrap(),
            "clublog adif {i}"
        );
        assert_eq!(sha1_hex(&qrz_adif(&cl)), c["clublogHash"].as_str().unwrap());
        let h = hamqth_fields(&row, lq, ld, "n0call", card.as_ref()).unwrap();
        assert_eq!(
            h.clone().into_iter().collect::<Vec<_>>(),
            entries(&c["hamqth"]),
            "hamqth fields {i}"
        );
        assert_eq!(
            hamqth_hash(&h),
            c["hamqthHash"].as_str().unwrap(),
            "hamqth hash {i}"
        );
        assert_eq!(
            hamqth_key(&h),
            c["hamqthKey"].as_str().unwrap(),
            "hamqth key {i}"
        );
        assert_eq!(
            serde_json::to_string(&wrl_contact(&row, "n0call").unwrap()).unwrap(),
            c["wrl"].as_str().unwrap(),
            "wrl {i}"
        );
    }
}

#[test]
fn stored_fields_holding_half_an_emoji_are_read_and_unreadable_ones_are_an_error() {
    let row = |fields| Row {
        fields,
        defaults: "",
        band: "20M",
        mode: "SSB",
        call: "K1ABC",
    };
    let f = qrz_fields(&row(r#"{"CALL":"K1ABC","COMMENT":"x\ud83c"}"#), "n0call").unwrap();
    // the half is carried, and leaves as U+FFFD where the record is not JSON
    assert_eq!(unhalf(&f["COMMENT"]), "x\u{fffd}");
    assert_eq!(to_json(&f["COMMENT"]).unwrap(), r#""x\ud83c""#);
    // `{...null}` is no fields in JavaScript; these throw
    for bad in ["{not json", ""] {
        assert!(qrz_fields(&row(bad), "n0call").is_err(), "{bad}");
    }
}

/// The values are what `hamqthHash(hamqthFields(row, 'N0CALL'))` and `JSON.stringify(wrlContact(row, 'N0CALL'))` give
/// in TypeScript for these fields: half a cut emoji stored, and a whole one the 100 unit limit on QTH cuts in two.
#[test]
fn half_a_character_hashes_and_records_as_typescript_does() {
    let q = "q".repeat(99);
    let fields = format!(
        r#"{{"CALL":"K1ABC","QSO_DATE":"20250510","TIME_ON":"1200","NAME":"x\ud83c","QTH":"{q}🎉","MODE":"SSB"}}"#
    );
    let row = Row {
        fields: &fields,
        defaults: "",
        band: "20m",
        mode: "SSB",
        call: "K1ABC",
    };
    assert_eq!(
        hamqth_hash_of(&row, 0, None, "N0CALL", None).unwrap(),
        "3463b664055643d95bcc53fc7aef4567635764f0"
    );
    assert_eq!(
        wrl_sent(&row, "N0CALL").unwrap(),
        format!(
            r#"{{"call":"K1ABC","timestamp":"2025-05-10T12:00:00Z","band":"20m","mode":"SSB","stationCallsign":"N0CALL","name":"x\ud83c","qth":"{q}\ud83c"}}"#
        )
    );
    // what is sent is that same text: TypeScript sends `JSON.stringify` of the contact
    assert_eq!(
        to_json(&wrl_contact(&row, "N0CALL").unwrap()).unwrap(),
        wrl_sent(&row, "N0CALL").unwrap()
    );
}
