//! Patients that the user has joined to one person. An account that sees the study of one of
//! them learns nothing of the others.

use super::*;
use viewer_library::StudyFilter;

/// Name, ID, and what is only in this study, for the studies 5 to 7.
const WHO: [(u32, &str, &str); 3] = [
    (5, "Meier^Hanna", "M-1"),
    (6, "Maier^Hanna", "M-1"),
    (7, "Meyer^Hanna", "OLD-7"),
];

/// As many images as the study has in its number.
fn study(n: u32, name: &str, id: &str) -> Vec<Vec<u8>> {
    let one = |image| {
        let mut object = slice(n, 1, image);
        for (tag, vr, text) in [
            (tags::PATIENT_NAME, VR::PN, name),
            (tags::PATIENT_ID, VR::LO, id),
            (tags::PATIENT_BIRTH_DATE, VR::DA, "19610517"),
        ] {
            object.put(DataElement::new(tag, vr, text));
        }
        file(object, uids::EXPLICIT_VR_LITTLE_ENDIAN)
    };
    (1..=n).map(one).collect()
}

#[test]
fn joined_patients_stay_apart_for_accounts() {
    let house = House::new();
    let ids = WHO.map(|(n, name, id)| house.import(&study(n, name, id)));
    let patients = ids.map(|s| house.library.spellings(s).unwrap()[0].patient);
    house.library.join_patients(&patients).unwrap();
    assert_eq!(house.library.studies_of_patient(ids[0]).unwrap().len(), 3);
    house
        .library
        .set_study_comment(ids[1], "seen by Maier")
        .unwrap();

    // The same study in each way that an account can have one.
    let guest = house.account("guest", Some(vec![]), true);
    house.server.share(guest, &[ids[0]], None).unwrap();
    let album = house.library.create_album("One").unwrap();
    house.library.add_to_album(album, &[ids[0]]).unwrap();
    house.account("album", Some(vec![album]), true);
    let filter = StudyFilter {
        patient_name: "Meier".into(),
        ..StudyFilter::default()
    };
    let smart = house.library.create_smart_album("Meier", &filter);
    house.account("smart", Some(vec![smart.unwrap()]), true);

    let hidden = ["Maier", "Meyer", "OLD-7", &study_uid(6), &study_uid(7)].map(str::to_owned);
    for name in ["guest", "album", "smart"] {
        let browser = house.log_in(name);
        let quiet = |reply: Reply| {
            let text = String::from_utf8_lossy(&reply.body);
            for word in &hidden {
                assert!(!text.contains(word.as_str()), "{name}: {word}");
            }
            for (header, value) in &reply.headers {
                assert_ne!(header, "warning", "{name}: {value}");
            }
            reply
        };
        let list = |query: &str| {
            let reply = quiet(browser.get(&format!("/api/studies{query}"))).json();
            assert_eq!(reply["more"], false, "{name} {query}");
            reply["studies"].as_array().unwrap().clone()
        };
        let all = list("");
        assert_eq!(all.len(), 1, "{name}");
        assert_eq!(
            [&all[0]["patient_id"], &all[0]["images"], &all[0]["series"]],
            [&Value::from("M-1"), &5.into(), &1.into()]
        );
        for (words, count) in [
            ("Meier", 1),
            ("M-1", 1),
            ("Hanna", 1),
            ("Maier", 0),
            ("Meyer", 0),
            ("OLD-7", 0),
            ("seen", 0),
        ] {
            assert_eq!(list(&format!("?text={words}")).len(), count, "{words}");
        }
        let own = quiet(browser.get(&format!("/api/studies/{}", ids[0].0)));
        assert_eq!(own.status, 200);
        assert_eq!(own.json()["series"].as_array().unwrap().len(), 1);
        for other in &ids[1..] {
            let target = format!("/api/studies/{}", other.0);
            assert_eq!(quiet(browser.get(&target)).status, 404);
            let ticket = quiet(browser.post(&format!("{target}/ticket"), ""));
            assert_eq!(ticket.status, 404);
        }

        let web = |target: &str| {
            let secret = basic(name, PASSWORD);
            quiet(get(house.port, &format!("/dicom-web/{target}"), &secret))
        };
        let count = |target: &str| match web(target).body.is_empty() {
            true => 0,
            false => web(target).json().as_array().unwrap().len(),
        };
        for (query, found) in [
            ("", 1),
            ("?PatientName=M*Hanna", 1),
            ("?PatientID=M-1", 1),
            ("?PatientBirthDate=19610517", 1),
            ("?PatientName=Maier*", 0),
            ("?PatientID=OLD-7", 0),
            ("?StudyDate=20240110-20240131", 1),
        ] {
            assert_eq!(count(&format!("studies{query}")), found, "{name} {query}");
        }
        for (n, status) in [(5, 200), (6, 404), (7, 404)] {
            let uid = study_uid(n);
            for part in ["", "/series", "/instances", "/metadata"] {
                let reply = get(
                    house.port,
                    &format!("/dicom-web/studies/{uid}{part}"),
                    &basic(name, PASSWORD),
                );
                assert_eq!(reply.status, status, "{name} {n}{part}");
            }
            assert_eq!(
                count(&format!("studies?StudyInstanceUID={uid}")),
                usize::from(n == 5)
            );
        }
        assert_eq!(count(&format!("studies/{}/instances", study_uid(5))), 5);
    }

    // Who may see all of them sees each with its own name.
    let all = house.log_in("all").get("/api/studies").json();
    let all = all["studies"].as_array().unwrap();
    for ((_, name, id), study) in WHO.iter().zip(ids) {
        let row = all.iter().find(|r| r["id"] == study.0).unwrap();
        assert_eq!(row["patient"], viewer_library::display_name(name));
        assert_eq!(row["patient_id"], *id);
    }
}
