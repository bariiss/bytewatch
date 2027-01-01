"""Build a coarse display overlay from the published EMODnet WGS84 line layers.

Run with the pinned EMODnet ZIP as the only argument. No GIS dependency,
network access or extraction to disk. See THIRD-PARTY.txt for attribution.
"""
import hashlib
import io
import math
import pathlib
import struct
import sys
import zipfile

URL = ("https://ows.emodnet-humanactivities.eu/geonetwork/srv/api/records/"
       "39ebe289-410b-4a5d-88a4-51bfcde538de/attachments/"
       "EMODnet_HA_Cables_Telecommunication_20261221.zip")
DIGEST = "478822a20266c76c0db71ab56a2b58f23863fb0b76eff4d623f1ad522c7a022a"


def lines(data):
    offset = 100
    while offset < len(data):
        words, = struct.unpack_from(">I", data, offset + 4)
        record = data[offset + 8:offset + 8 + words * 2]
        offset += 8 + len(record)
        kind, = struct.unpack_from("<I", record)
        if not kind:
            continue
        if kind != 3 or len(record) != words * 2:
            raise ValueError("Expected PolyLine")
        count, size = struct.unpack_from("<II", record, 36)
        starts = (*struct.unpack_from(f"<{count}I", record, 44), size)
        coords = list(struct.iter_unpack("<dd", record[44 + 4 * count:]))
        if size != len(coords):
            raise ValueError("Point count mismatch")
        for begin, end in zip(starts, starts[1:]):
            yield coords[begin:end]


def main():
    if len(sys.argv) != 2:
        raise SystemExit(f"Pass the archive from {URL}")
    raw = pathlib.Path(sys.argv[1]).read_bytes()
    if hashlib.sha256(raw).hexdigest() != DIGEST:
        raise SystemExit("Unexpected archive. Verify edition, sources and licensing before updating.")
    # Quantize to tenths of a degree for regional display. Merge duplicates.
    edges = set()
    with zipfile.ZipFile(io.BytesIO(raw)) as z:
        for name in z.namelist():
            if not name.endswith(".shp"):
                continue
            projection = z.read(name[:-3] + "prj")
            if not projection.startswith(b"GEOGCS") or b"WGS" not in projection:
                raise ValueError("Review projection")
            for line in lines(z.read(name)):
                prev = None
                for lon, lat in line:
                    if not (-180 <= lon <= 180 and -90 <= lat <= 90):
                        raise ValueError("Invalid WGS84 point")
                    point = (round(lon * 10), round(lat * 10))
                    if prev and point != prev and math.dist(prev, point) < 1800:
                        edges.add(tuple(sorted((prev, point))))
                    prev = point
    if not edges:
        raise ValueError("Missing cable layers")
    out = pathlib.Path(__file__).with_name("fiber.bin")
    out.write_bytes(b"".join(struct.pack("<hhhh", *a, *b) for a, b in sorted(edges)))
    print(len(edges), "schematic segments")


if __name__ == "__main__":
    main()
