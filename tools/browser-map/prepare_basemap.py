#!/usr/bin/env python3
"""Download a small raster basemap once so Rusty TAK can serve it without internet access.

Run this on a machine with internet access, then copy the output directory to the
server and start it with --map-basemap DIR. The default source is the public-domain
USGS National Map topographic service, which labels roads and named features.
"""

import argparse
from datetime import datetime, timezone
from io import BytesIO
import json
import math
from pathlib import Path
import sys
import time
from urllib.request import Request, urlopen

USGS_TOPO = "https://basemap.nationalmap.gov/arcgis/rest/services/USGSTopo/MapServer/tile/{z}/{y}/{x}"
USGS_ATTRIBUTION = "USGS The National Map: National Boundaries Dataset, 3DEP Elevation Program, " \
    "Geographic Names Information System, National Hydrography Dataset, National Land Cover " \
    "Database, National Structures Dataset, and National Transportation Dataset"
MAX_TILES = 2000
MAX_TILE_BYTES = 1024 * 1024
FORMATS = {b"\x89PNG\r\n\x1a\n": "png", b"\xff\xd8\xff": "jpg"}


def tile_range(west, south, east, north, zoom):
    n = 2 ** zoom

    def column(lon):
        return min(n - 1, int((lon + 180) / 360 * n))

    def row(lat):
        lat = math.radians(lat)
        return min(n - 1, int((1 - math.asinh(math.tan(lat)) / math.pi) / 2 * n))

    return range(column(west), column(east) + 1), range(row(north), row(south) + 1)


def image_format(data):
    return next((name for magic, name in FORMATS.items() if data.startswith(magic)), None)


def darken_topo(data, kind):
    from PIL import Image, ImageOps

    with Image.open(BytesIO(data)) as original:
        rgb = original.convert("RGB")
        has_alpha = "A" in original.getbands() or "transparency" in original.info
        alpha = original.convert("RGBA").getchannel("A") if has_alpha else None
    # Reverse the paper and ink luminance. Blend in a little of the source
    # color so water and major roads retain a subtle distinction.
    dark = ImageOps.colorize(ImageOps.grayscale(rgb), "#dedee3", "#111114", mid="#77777e")
    tile = Image.blend(dark, rgb, 0.09)
    if alpha is not None:
        tile.putalpha(alpha)
    output = BytesIO()
    if kind == "jpg":
        tile.save(output, format="JPEG", quality=90)
    else:
        tile.save(output, format="PNG")
    return output.getvalue()


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--bounds", required=True,
                        help="WEST,SOUTH,EAST,NORTH in decimal degrees, e.g. -110.02,34.975,-109.95,35.03")
    parser.add_argument("--min-zoom", type=int, default=11)
    parser.add_argument("--max-zoom", type=int, default=16)
    parser.add_argument("--name", required=True, help="Name shown to map operators")
    parser.add_argument("--source", default=USGS_TOPO, help="Tile URL with {z}, {x} and {y}")
    parser.add_argument("--attribution", help="Required with a non-default --source")
    parser.add_argument("--out", required=True, type=Path, help="New directory to create")
    parser.add_argument("--delay", type=float, default=0.1, help="Seconds between requests")
    parser.add_argument("--dark", action="store_true", help="Render light topographic tiles for low light (requires Pillow)")
    args = parser.parse_args()

    try:
        west, south, east, north = (float(v) for v in args.bounds.split(","))
    except ValueError:
        parser.error("--bounds needs four comma-separated numbers")
    if not (-180 <= west < east <= 180 and -85 <= south < north <= 85):
        parser.error("--bounds must be WEST,SOUTH,EAST,NORTH within Web Mercator limits")
    if not 0 <= args.min_zoom <= args.max_zoom <= 20:
        parser.error("zoom levels must satisfy 0 <= min <= max <= 20")
    if not all(p in args.source for p in ("{z}", "{x}", "{y}")) or not args.source.startswith("https://"):
        parser.error("--source must be an HTTPS URL containing {z}, {x} and {y}")
    attribution = args.attribution or (USGS_ATTRIBUTION if args.source == USGS_TOPO else None)
    if not attribution:
        parser.error("--attribution is required with a custom --source")
    if args.out.exists():
        parser.error(f"{args.out} already exists; choose a new directory")
    if args.dark:
        import importlib.util

        if importlib.util.find_spec("PIL") is None:
            parser.error("--dark requires Pillow; run with uv run --no-project --with Pillow")

    plan = []
    for zoom in range(args.min_zoom, args.max_zoom + 1):
        columns, rows = tile_range(west, south, east, north, zoom)
        plan.extend((zoom, x, y) for x in columns for y in rows)
    if len(plan) > MAX_TILES:
        parser.error(f"{len(plan)} tiles requested; reduce the area or zoom range (limit {MAX_TILES})")

    staging = args.out.with_name(args.out.name + ".partial")
    staging.mkdir(parents=True)
    kind = None
    for index, (zoom, x, y) in enumerate(plan, 1):
        url = args.source.format(z=zoom, x=x, y=y)
        with urlopen(Request(url, headers={"User-Agent": "rusty-tak-basemap-prep"}), timeout=30) as response:
            data = response.read(MAX_TILE_BYTES + 1)
        found = image_format(data)
        if len(data) > MAX_TILE_BYTES or found is None or (kind and found != kind):
            raise SystemExit(f"Unexpected tile content from {url}; nothing was published")
        kind = found
        if args.dark:
            data = darken_topo(data, kind)
            if len(data) > MAX_TILE_BYTES:
                raise SystemExit(f"Dark tile exceeds the size limit at {url}; nothing was published")
        path = staging / str(zoom) / str(x) / f"{y}.{kind}"
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_bytes(data)
        if index % 50 == 0 or index == len(plan):
            print(f"{index}/{len(plan)} tiles", file=sys.stderr, flush=True)
        time.sleep(args.delay)
    (staging / "metadata.json").write_text(json.dumps({
        "name": args.name,
        "attribution": attribution,
        "bounds": [west, south, east, north],
        "minzoom": args.min_zoom,
        "maxzoom": args.max_zoom,
        "format": kind,
        "source": args.source,
        "tone": "dark" if args.dark else "source",
        "prepared": datetime.now(timezone.utc).isoformat(timespec="seconds"),
        "tiles": len(plan),
    }, indent=2) + "\n")
    staging.rename(args.out)
    print(f"Prepared {len(plan)} {kind} tiles in {args.out}")


if __name__ == "__main__":
    main()
