//! What our own pages ask for.

use super::*;

#[test]
fn the_list_and_its_conditions() {
    let house = House::new();
    let all = house.log_in("all");
    let ids = |target: &str| -> Vec<String> {
        let found = all.get(target).json();
        let rows = found["studies"].as_array().unwrap().clone();
        let id = |r: &Value| r["patient_id"].as_str().unwrap().to_owned();
        rows.iter().map(id).collect()
    };
    assert_eq!(ids("/api/studies"), ["ID3", "ID2", "ID1"]);
    assert_eq!(ids("/api/studies?text=patient2"), ["ID2"]);
    assert_eq!(ids("/api/studies?from=20240112&to=20240112"), ["ID2"]);
    assert_eq!(ids("/api/studies?from=20240112"), ["ID3", "ID2"]);
    assert_eq!(ids("/api/studies?offset=2"), ["ID1"]);
    assert!(ids("/api/studies?modality=MR").is_empty());
    assert_eq!(all.get("/api/studies?from=yesterday").status, 400);
    assert_eq!(all.get("/api/studies?album=1").status, 400);
    // A name with tags in it comes as text in JSON, and the type says so.
    let found = all.get("/api/studies?text=ID1");
    assert_eq!(found.header("content-type"), Some("application/json"));
    let name = found.json()["studies"][0]["patient"].clone();
    assert!(name.as_str().unwrap().contains("<script>"));
}

#[test]
fn an_image_with_its_values() {
    let house = House::new();
    let all = house.log_in("all");
    let study = house.id(3).0;
    let opened = all.get(&format!("/api/studies/{study}")).json();
    let series = &opened["series"][0];
    assert_eq!(series["frames"], 2);
    let series = series["id"].as_i64().unwrap();
    let target = format!("/api/studies/{study}/series/{series}");
    let frame = all.get(&format!("{target}/frames/1"));
    assert_eq!(frame.status, 200);
    let body = &frame.body;
    assert_eq!(&body[..4], b"HWF1");
    assert_eq!(body.len(), 52 + 8 * 8 * 2);
    assert_eq!(body[4..12], [8, 0, 0, 0, 8, 0, 0, 0]);
    let real = |at: usize| f32::from_le_bytes(body[at..at + 4].try_into().unwrap());
    // Pixel n of image i is 7 n + i, less 1024 by its rescale.
    let first = real(20);
    assert!([-1023.0, -1022.0].contains(&first));
    let last = u16::from_le_bytes(body[body.len() - 2..].try_into().unwrap());
    assert_eq!(f32::from(last) * real(16) + first, 63.0 * 7.0 + first);
    let picture = all.get(&format!("{target}/picture"));
    assert_eq!(picture.header("content-type"), Some("image/png"));
    assert_eq!(&picture.body[..4], b"\x89PNG");
}

#[test]
fn a_study_as_a_zip_file() {
    let house = House::new();
    let all = house.log_in("all");
    let study = house.id(1).0;
    let ticket = all.post(&format!("/api/studies/{study}/ticket"), "{}");
    let ticket = ticket.json()["ticket"].as_str().unwrap().to_owned();
    // As a browser follows a link: with the cookie alone.
    let cookie = format!("Cookie: viewer={}\r\n", all.cookie);
    let target = format!("/api/download/{ticket}");
    assert_eq!(get(house.port, &target, "").status, 404);
    let zip = get(house.port, &target, &cookie);
    assert_eq!(zip.status, 200);
    let name = zip.header("content-disposition").unwrap();
    assert_eq!(name, "attachment; filename=\"study.zip\"");
    assert_eq!(get(house.port, &target, &cookie).status, 404, "used up");

    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(zip.body)).unwrap();
    let names: Vec<String> = zip.file_names().map(|n| n.unwrap().into_owned()).collect();
    assert_eq!(
        names,
        ["SERIES001/IMAGE00001.dcm", "SERIES001/IMAGE00002.dcm"]
    );
    let stored = house.library.study_files(house.id(1)).unwrap();
    let mut bytes = Vec::new();
    zip.by_index(0).unwrap().read_to_end(&mut bytes).unwrap();
    assert_eq!(bytes, std::fs::read(&stored[0].path).unwrap());
}

/// A file that goes away while it is sent must not look like the whole study.
#[test]
fn a_broken_download_is_seen_as_broken() {
    let house = House::new();
    let all = house.log_in("all");
    let files = house.library.study_files(house.id(1)).unwrap();
    std::fs::remove_file(&files[1].path).unwrap();
    let study = house.id(1).0;
    let ticket = all.post(&format!("/api/studies/{study}/ticket"), "{}");
    let ticket = ticket.json()["ticket"].as_str().unwrap().to_owned();
    let request = format!(
        "GET /api/download/{ticket} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\n\
         Cookie: viewer={}\r\n\r\n",
        house.port, all.cookie
    );
    assert!(raw(house.port, &request).is_none());
}

/// The page takes patient data off the screen by these.
#[test]
fn the_page_is_told_when_its_session_ends() {
    let house = House::new();
    let body = log_in_body("all", PASSWORD);
    let given = post(house.port, "/api/login", "", &body).json();
    assert_eq!(given["ends"][0], 1800);
    let whole = given["ends"][1].as_u64().unwrap();
    assert!((12 * 3600 - 5..=12 * 3600).contains(&whole), "{whole}");
    let again = house.log_in("all").get("/api/session").json();
    assert!(again["ends"][0] == 1800 && again["ends"][1].as_u64().unwrap() <= whole);
}
