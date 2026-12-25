"""Looks at the web server of the viewer with a real browser and with another DICOMweb program.

    web.py ADDRESS NAME PASSWORD PICTURES

Called by the flow part "network" while the viewer runs. The studies are those of
`examples/make_test_data/network.rs`. PICTURES is the beginning of the names of the pictures.
"""

import faulthandler
import io
import os
import re
import socket
import ssl
import sys
import tempfile
import time
import zipfile
from pathlib import Path
from urllib.parse import urlsplit

import numpy as np
import pydicom
import requests
from dicomweb_client.api import DICOMwebClient
from dicomweb_client.session_utils import create_session_from_user_pass
from playwright.sync_api import expect, sync_playwright

ADDRESS, NAME, PASSWORD, PICTURES = sys.argv[1:]
# Also what was said before it is stopped.
sys.stdout.reconfigure(line_buffering=True)
FOLDER = Path(os.environ.get("VIEWER_WEB_FILES", "."))
WIDTHS = [1000, 1600, 2752]


STARTED = time.monotonic()


def at(what):
    """Where it is, for the case that it is stopped."""
    print(f"{time.monotonic() - STARTED:6.1f} s: {what}")


def sent():
    """The files that were made for the test, by the UID of the image."""
    files = [*(FOLDER / "data").rglob("*.dcm"), *(FOLDER / "data-archive").rglob("*.dcm")]
    return {d.SOPInstanceUID: d for d in map(pydicom.dcmread, files)}


def dicomweb(verify):
    """Everything that dicomweb-client asks for, compared with the files."""
    files = sent()
    session = create_session_from_user_pass(NAME, PASSWORD)
    session.verify = verify
    client = DICOMwebClient(ADDRESS + "dicom-web", session=session)
    studies = client.search_for_studies()
    uids = {s["0020000D"]["Value"][0] for s in studies}
    assert uids == {d.StudyInstanceUID for d in files.values()}, "other studies"
    found = client.search_for_studies(search_filters={"PatientID": "EX-2103"})
    assert len(found) == 1 and found[0]["00100020"]["Value"] == ["EX-2103"], "the search"

    seen = 0
    for study in uids:
        for series in client.search_for_series(study):
            series = series["0020000E"]["Value"][0]
            whole = client.retrieve_series_metadata(study, series)
            assert len(whole) == len(client.search_for_instances(study, series))
            for one in whole:
                uid = pydicom.Dataset.from_json(one).SOPInstanceUID
                wanted = files[uid]
                got = client.retrieve_instance(study, series, uid)
                assert np.array_equal(got.pixel_array, wanted.pixel_array), "other pixels"
                assert got.PatientName == wanted.PatientName
                frame = client.retrieve_instance_frames(study, series, uid, [1])
                assert b"".join(frame) == wanted.PixelData, "another frame"
                seen += 1
    assert seen == len(files), f"{seen} images instead of {len(files)}"
    # An image as a picture.
    one = next(iter(files.values()))
    where = one.StudyInstanceUID, one.SeriesInstanceUID, one.SOPInstanceUID
    picture = client.retrieve_instance_rendered(*where, media_types=("image/png",))
    assert picture.startswith(b"\x89PNG"), "no picture"
    print(f"dicomweb-client has read {len(uids)} studies with {seen} images, all as they were")


def refused(verify):
    """What has to be refused by the real program too."""

    def ask(path, method="GET", **more):
        return requests.request(method, ADDRESS + path, verify=verify, timeout=30, **more)

    for path in ["api/studies", "dicom-web/studies", "api/account"]:
        assert ask(path).status_code in (401, 404), path
    assert ask("dicom-web/studies", auth=(NAME, "not the password")).status_code in (401, 429)
    assert ask("", headers={"Host": "elsewhere.example"}).status_code >= 400
    login = {"name": NAME, "password": PASSWORD}
    foreign = {"Origin": "https://elsewhere.example"}
    assert ask("api/login", "POST", json=login, headers=foreign).status_code >= 400
    answer = ask("dicom-web/studies", "POST", data=b"x", auth=(NAME, PASSWORD))
    assert answer.status_code >= 400
    page = ask("")
    assert "default-src 'none'" in page.headers["Content-Security-Policy"]
    assert "no-store" in page.headers["Cache-Control"]
    assert not any(h.lower().startswith("access-control") for h in page.headers)
    # Until the pause after the wrong password is over.
    for _ in range(60):
        answer = ask("dicom-web/studies", auth=(NAME, PASSWORD))
        if answer.status_code != 429:
            break
        time.sleep(int(answer.headers["Retry-After"]))
    assert answer.status_code == 200
    print("everything that has to be refused was refused")


def only_here():
    """Nobody else can reach it: it does not listen on the address of this computer."""
    port = urlsplit(ADDRESS).port
    own = {a[4][0] for a in socket.getaddrinfo(socket.gethostname(), None, socket.AF_INET)}
    for address in own - {"127.0.0.1"}:
        with socket.socket() as s:
            s.settimeout(3)
            assert s.connect_ex((address, port)) != 0, "it listens for others"
    print(f"not reachable at {len(own - {'127.0.0.1'})} other addresses of this computer")


def nothing_covered(page):
    """No control of the viewer lies over another one or over the texts in the corners."""
    names = ["#dock", "#top-left", "#top-right", "#bottom-left", "#bottom-right"]
    names += ["#side-left", "#side-right", "#side-top", "#side-bottom"]
    boxes = {n: page.locator(n).bounding_box() for n in names}
    boxes = {n: b for n, b in boxes.items() if b and b["width"] and b["height"]}
    assert "#dock" in boxes
    for a, p in boxes.items():
        for b, q in boxes.items():
            apart = (
                p["x"] + p["width"] <= q["x"]
                or q["x"] + q["width"] <= p["x"]
                or p["y"] + p["height"] <= q["y"]
                or q["y"] + q["height"] <= p["y"]
            )
            assert a >= b or apart, f"{a} and {b} overlap at {page.viewport_size}"


def pixels(page):
    script = """() => {
      const c = document.getElementById("canvas");
      if (!c.width || !c.height) return 0;
      const d = c.getContext("2d").getImageData(0, 0, c.width, c.height).data;
      let sum = 0;
      for (let i = 0; i < d.length; i += 4) sum += d[i];
      return sum;
    }"""
    return page.evaluate(script)


def pages():
    """As a person uses it, with pictures."""
    encrypted = ADDRESS.startswith("https:")
    with sync_playwright() as play:
        browser = play.chromium.launch(channel=os.environ.get("VIEWER_WEB_BROWSER", "msedge") or None)
        context = browser.new_context(ignore_https_errors=encrypted, accept_downloads=True)
        page = context.new_page()
        wrong, elsewhere = [], []
        page.on("pageerror", lambda e: wrong.append(str(e)))
        page.on("console", lambda m: wrong.append(m.text) if m.type == "error" else None)
        page.on("request", lambda r: None if r.url.startswith((ADDRESS, "blob:", "data:")) else elsewhere.append(r.url))

        def shoot(name):
            for width in WIDTHS:
                page.set_viewport_size({"width": width, "height": 1000})
                page.wait_for_timeout(300)
                if name == "viewer":
                    nothing_covered(page)
                page.screenshot(path=f"{PICTURES}-{name}-{width}.png")

        # Only the time of day can be put forward. The timers stay those of the browser: with the
        # clock of Playwright, Edge did not answer any more.
        page.add_init_script("""(() => {
          const now = Date.now.bind(Date);
          let ahead = 0;
          Date.now = () => now() + ahead;
          window.putForward = (seconds) => { ahead += seconds * 1000; };
        })()""")
        page.goto(ADDRESS)
        page.wait_for_selector("#login:not([hidden])")
        shoot("login")
        page.fill("#name", NAME)
        page.fill("#password", "not the password")
        page.click("#login-form button")
        expect(page.locator("#login-error")).not_to_be_empty()
        page.fill("#password", PASSWORD)
        page.click("#login-form button")
        # Failed attempts hold up the next one, longer each time.
        for _ in range(20):
            page.wait_for_timeout(1500)
            if page.locator("#list").is_visible():
                break
            assert "Try again in" in page.inner_text("#login-error")
            page.click("#login-form button")
        page.wait_for_selector("#list:not([hidden]) #rows tr")
        wrong.clear()
        assert page.locator("#rows tr").count() == 4
        at("logged in")
        shoot("list")
        cookies = context.cookies()
        assert cookies and all(c["httpOnly"] and c["sameSite"] == "Strict" for c in cookies)
        assert all(c["secure"] for c in cookies)
        page.fill("#text", "EX-2103")
        page.click("#search button")
        expect(page.locator("#rows tr")).to_have_count(1)
        page.fill("#text", "")
        page.click("#search button")
        expect(page.locator("#rows tr")).to_have_count(4)

        at("searched")
        # The server has too much to do: the first image is asked for again, and the last one a
        # limited number of times.
        busy, tries = {"6": 2, "0": 99}, {"6": 0, "0": 0}

        def crowded(route):
            frame = route.request.url.rsplit("/", 1)[1]
            tries[frame] += 1
            if tries[frame] <= busy[frame]:
                body = '{"error": "too much at once; try again"}'
                return route.fulfill(status=503, content_type="application/json", body=body)
            return route.continue_()

        page.route(re.compile(r"/frames/[06]$"), crowded)
        page.locator("#rows tr", has_text="Study 2100").click()
        page.wait_for_selector("#viewer:not([hidden])")
        expect(page.locator("#bottom-left")).not_to_be_empty()
        page.wait_for_timeout(1000)
        shoot("viewer")
        sides = [page.inner_text(f"#side-{s}") for s in ["left", "right", "top", "bottom"]]
        assert sides == ["R", "L", "A", "P"], sides
        first = pixels(page)
        assert first > 0, "the image is black"
        at("the viewer shows an image")
        assert tries["6"] == 3, tries
        page.wait_for_timeout(9000)
        assert tries["0"] == 5, tries
        page.unroute(re.compile(r"/frames/[06]$"))
        wrong[:] = [w for w in wrong if "503" not in w]
        # Somebody goes there: it is tried once more.
        page.keyboard.press("Home")
        expect(page.locator("#bottom-left")).to_have_text("Image 1/12")
        page.wait_for_timeout(500)
        assert pixels(page) > 0, "the image is not tried again"
        page.keyboard.press("End")
        page.wait_for_timeout(500)
        first = pixels(page)
        at("busy for a while")
        # Scroll, window, zoom and play.
        page.hover("#canvas")
        page.mouse.wheel(0, -300)
        page.wait_for_timeout(700)
        page.screenshot(path=f"{PICTURES}-scrolled.png")
        assert pixels(page) != first, "scrolling changes nothing"
        box = page.locator("#canvas").bounding_box()
        x, y = box["x"] + box["width"] / 2, box["y"] + box["height"] / 2
        for tool in ["window", "zoom"]:
            before = pixels(page)
            page.click(f"[data-tool={tool}]")
            page.mouse.move(x, y)
            page.mouse.down()
            page.mouse.move(x + 90, y - 90, steps=5)
            page.mouse.up()
            page.wait_for_timeout(700)
            page.screenshot(path=f"{PICTURES}-{tool}.png")
            assert pixels(page) != before, f"{tool} changes nothing"
        at("scrolled and changed the window")
        page.click("#play")
        seen = set()
        for _ in range(12):
            page.wait_for_timeout(120)
            seen.add(pixels(page))
        assert len(seen) > 3, "it does not play"
        page.click("#play")

        at("played")
        with page.expect_download() as loading:
            page.click("#download")
        with tempfile.TemporaryDirectory() as folder:
            file = Path(folder) / "study.zip"
            loading.value.save_as(file)
            inside = zipfile.ZipFile(io.BytesIO(file.read_bytes()))
            images = [pydicom.dcmread(io.BytesIO(inside.read(n))) for n in inside.namelist() if n.endswith(".dcm")]
        files = sent()
        assert len(images) == 12, f"{len(images)} files in the download"
        assert all(np.array_equal(i.pixel_array, files[i.SOPInstanceUID].pixel_array) for i in images)

        at("downloaded")
        # Nobody is there any more: after half an hour nothing of the patient is left.
        page.evaluate("putForward(1700)")
        page.wait_for_timeout(16_000)
        assert page.locator("#viewer").is_visible() and pixels(page) > 0
        page.evaluate("putForward(200)")
        page.wait_for_selector("#login:not([hidden])")
        expect(page.locator("#login-error")).to_contain_text("session has ended")
        assert pixels(page) == 0, "the image is left"
        text = page.evaluate("document.body.textContent")
        assert not any(w in text for w in ["Study 2100", "EX-21", "Example"]), "names are left"
        at("the session has ended")
        shoot("ended")
        page.fill("#name", NAME)
        page.fill("#password", PASSWORD)
        page.click("#login-form button")
        page.wait_for_selector("#list:not([hidden]) #rows tr")
        page.click("#logout")
        page.wait_for_selector("#login:not([hidden])")
        assert page.locator("#rows tr").count() == 0, "names are left after the log-out"
        assert not wrong, wrong
        assert not elsewhere, "it asks other servers"
        browser.close()
    print("the browser has seen everything")


def certificate():
    """The certificate that the server shows, to be trusted for this test alone."""
    where = urlsplit(ADDRESS)
    text = ssl.get_server_certificate((where.hostname, where.port))
    file = Path(tempfile.mkdtemp()) / "certificate.pem"
    file.write_text(text)
    return str(file)


# Some calls of the browser have no limit: after this time the script says where it is, and ends.
faulthandler.dump_traceback_later(220, exit=True)
verify = certificate() if ADDRESS.startswith("https:") else True
refused(verify)
only_here()
dicomweb(verify)
pages()
