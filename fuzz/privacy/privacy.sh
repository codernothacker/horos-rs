#!/bin/bash
# As privacy.ps1, on macOS and without the titles of the windows, which need a permission.
# It opens windows for some minutes. From the main folder:
#   privacy.sh PART OUT     base, pacs, mpr or restart; OUT is a new folder
# The part "pacs" has an archive if DCMTK is installed. VIEWER is the folder with the program
# and the examples, target/release if it is not given.
set -euo pipefail
part=$1; mkdir "$2"; out=$(cd "$2" && pwd)
here=$(cd "$(dirname "$0")" && pwd)
viewer=$(cd "${VIEWER:-target/release}" && pwd)
of=$part; [ "$part" != restart ] || of=base
cd "$out"
mkdir qzwfolder tmp logs logs/flow
"$viewer/examples/make_test_data" "$of" data
marked=(data); [ ! -d data-archive ] || marked+=(data-archive)
python3 "$here/check.py" mark "${marked[@]}"
mv data qzwfolder/data
archive=
trap '[ -z "$archive" ] || kill $archive' EXIT
if [ "$part" = pacs ] && command -v dcmqrscp > /dev/null; then
  mkdir area
  printf '%s\n' "NetworkTCPPort = 21112" "MaxPDUSize = 16384" "MaxAssociations = 8" \
    "HostTable BEGIN" "viewer = (VIEWER, 127.0.0.1, 21113)" "HostTable END" \
    "VendorTable BEGIN" "VendorTable END" "AETable BEGIN" \
    "ARCHIVE $out/area RW (50, 1024mb) ANY" "AETable END" > dcmqrscp.cfg
  dcmqrscp -v -dhl -c dcmqrscp.cfg > dcmqrscp.txt 2>&1 & archive=$!
  sleep 2
  storescu -aec ARCHIVE +sd 127.0.0.1 21112 data-archive
  export VIEWER_FLOW_ARCHIVE_PORT=21112 VIEWER_FLOW_LISTENER_PORT=21113
  export VIEWER_FLOW_ARCHIVE_AREA=$out/area VIEWER_FLOW_ARCHIVE_DATA=$out/data-archive
fi
touch start.txt; sleep 1
run() { # NAME ARGUMENTS...
  local name=$1 code=0; shift; mkdir -p "logs/$name"
  # Backtraces, as they may hold values too.
  TMPDIR=$out/tmp RUST_BACKTRACE=1 "$viewer/viewer-app" --flow "logs/$name" "$@" \
    > "logs/$name.txt" 2> "logs/$name.err.txt" || code=$?
  echo "$name: exit code $code; $(tail -1 "logs/$name.err.txt")"
  return $code
}
run flow --library library --import qzwfolder/data --flow-part "$part"
if [ "$part" = base ]; then
  cp "$(find qzwfolder/data -name '*.dcm' | head -1)" qzwfolder/file
  cp -R library qzwfolder/damaged
  python3 -c 'import sys
for name in sys.argv[1:]:
    data = bytearray(open(name, "rb").read())
    data[::97] = bytes([255]) * len(data[::97])
    open(name, "wb").write(data)' qzwfolder/damaged/*.sqlite*
  mkdir -p qzwfolder/closed/library.sqlite
  wrong() { run "$1" --library "qzwfolder/$2" --import "qzwfolder/$3" --flow-limit 60 || true; }
  wrong wrong-1 new missing
  wrong wrong-2 file data
  wrong wrong-3 damaged data
  wrong wrong-4 closed data
fi
crashes=(); for f in ~/Library/Logs/DiagnosticReports/viewer-app*; do [ ! -f "$f" ] || crashes+=("$f"); done
python3 "$here/check.py" search start.txt --library library logs tmp ${crashes[@]+"${crashes[@]}"}
