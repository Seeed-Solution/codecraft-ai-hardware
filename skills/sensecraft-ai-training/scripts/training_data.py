"""One ordered dataset for the local preview, annotation and training commands."""

import base64
import hashlib
import io
import json
import math
import uuid
from functools import lru_cache
from pathlib import Path

PLAN = ".sensecraft-collection.json"
SELECTION = ".sensecraft-selection.json"
RECORD = ".sensecraft-record.json"


def write_json(path, value):
    # The preview polls while a separate agent process may be updating the file.
    tmp = path.with_name(f".{uuid.uuid4().hex}.tmp")
    try:
        tmp.write_text(json.dumps(value, ensure_ascii=False), encoding="utf-8")
        tmp.replace(path)
    finally:
        tmp.unlink(missing_ok=True)


def valid_name(name):
    return (isinstance(name, str) and name and not name.startswith(".")
            and name == name.strip() and name.isprintable()
            and not any(c in name for c in '/\\:*?"<>|'))


def validate_groups(root, groups):
    if not isinstance(groups, list) or not groups or not all(valid_name(g) for g in groups):
        raise ValueError("Provide valid group names without path separators.")
    if len({g.casefold() for g in groups}) != len(groups):
        raise ValueError("Group names must be unique.")
    if any((root / g).is_symlink() for g in groups):
        raise ValueError("Group folders cannot be symbolic links.")
    return groups


def read_plan(root):
    path = root / PLAN
    if not path.exists():
        return None
    plan = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(plan, dict) or plan.get("task") not in ("classification", "detection", "audio"):
        raise ValueError("Invalid collection plan.")
    validate_groups(root, plan.get("groups"))
    if plan["task"] == "detection" and len(plan["groups"]) != 1:
        raise ValueError("Image detection needs exactly one object group.")
    return plan


def select_group(root, group):
    plan = read_plan(root)
    if not plan or group not in plan["groups"]:
        raise ValueError("Select a group in the current collection plan.")
    write_json(root / SELECTION, {"group": group, "revision": uuid.uuid4().hex})


def is_photo(path):
    return (not path.name.startswith(".") and "\\" not in path.name
            and path.suffix.lower() in {".jpg", ".jpeg", ".png"}
            and not path.parent.is_symlink() and not path.is_symlink() and path.is_file())


def photos(folder):
    if folder.is_symlink() or not folder.is_dir():
        raise ValueError(f"Missing or invalid group: {folder.name}")
    return sorted(filter(is_photo, folder.iterdir()), key=lambda p: (p.stat().st_mtime_ns, p.name))


@lru_cache(maxsize=2048)
def _file_info(path, stamp, length):
    # Cache image metadata only, never retain user photo bytes between preview polls.
    return inspect_image(path.read_bytes())


def file_info(path):
    stat = path.stat()
    return _file_info(path, stat.st_mtime_ns, stat.st_size)


def save_photo(root, groups, group, raw):
    if group not in groups or (root / group).is_symlink():
        raise ValueError("Unknown capture group.")
    _, digest, mime = inspect_image(raw)
    if mime != "image/jpeg":
        raise ValueError("Capture must be a JPEG.")
    for name in groups:
        for path in photos(root / name):
            if file_info(path)[1] == digest:
                raise DuplicateImage("Duplicate image. Change the scene and try again.")
    name = uuid.uuid4().hex
    path = root / group / f"{name}.jpg"
    temp = path.with_name(f".{name}.tmp")
    try:
        with temp.open("xb") as stream:
            stream.write(raw)
        temp.replace(path)
    finally:
        temp.unlink(missing_ok=True)
    return path


class DuplicateImage(ValueError):
    pass


def inspect_image(raw, seen=None):
    """Decode pixels, not just the header. Detect copies even with different metadata."""
    try:
        from PIL import Image
    except ImportError as exc:
        raise ValueError("Install Pillow before collecting or training images.") from exc
    try:
        with Image.open(io.BytesIO(raw), formats=("JPEG", "PNG")) as im:
            # Pillow JPEG objects may omit is_animated; treat missing as still.
            if min(im.size) < 2 or getattr(im, "is_animated", False):
                raise ValueError("Use a still image, not a placeholder.")
            if im.getexif().get(274, 1) != 1:
                raise ValueError("Normalize image orientation before labeling or training.")
            im.load()
            digest = hashlib.sha256(str(im.size).encode() + im.convert("RGB").tobytes()).hexdigest()
            size = im.size
            mime = Image.MIME[im.format]
    except (OSError, SyntaxError, Image.DecompressionBombError) as exc:
        raise ValueError("Cannot decode image. Supply a complete JPEG or PNG.") from exc
    if seen is not None:
        if digest in seen:
            raise ValueError("Duplicate image. Change the scene before capturing again.")
        seen.add(digest)
    return size, digest, mime


def decode_image(text):
    if not isinstance(text, str):
        raise ValueError("Expected a Base64 image.")
    return base64.b64decode(text.split(",", 1)[-1], validate=True)


def check_boxes(boxes, size):
    if not isinstance(boxes, list):
        raise ValueError("Expected a list of boxes.")
    result = []
    for box in boxes:
        keys = ("x", "y", "width", "height")
        if not isinstance(box, dict) or not all(
            type(box.get(k)) in (int, float) and math.isfinite(box[k]) for k in keys
        ):
            raise ValueError("Boxes require finite pixel coordinates.")
        x, y, w, h = (box[k] for k in keys)
        if x < 0 or y < 0 or w <= 0 or h <= 0 or x + w > size[0] or y + h > size[1]:
            raise ValueError("Box must lie inside the image and have positive area.")
        item = {k: box[k] for k in keys}
        if item in result:
            raise ValueError("Duplicate box.")
        result.append(item)
    return result


def annotation_file(path):
    return path.with_name(f".{path.name}.boxes.json")


def read_boxes(path, digest, size):
    sidecar = annotation_file(path)
    if not sidecar.exists():
        return []
    data = json.loads(sidecar.read_text(encoding="utf-8"))
    # A replacement image with the same file name must be annotated again.
    return check_boxes(data["rects"], size) if data.get("digest") == digest else []


def save_boxes(path, rects):
    """Write verified pixel boxes for one photo, the same sidecar the review page saves."""
    size, digest, _ = inspect_image(path.read_bytes())
    rects = check_boxes(rects, size)
    if not rects:
        raise ValueError("Boxes must not be empty.")
    write_json(annotation_file(path), {"digest": digest, "rects": rects})
    return rects


def detection_payload(folder, label, limit=None):
    plan = read_plan(folder)
    if plan:
        if plan["task"] != "detection" or plan["groups"] != [label]:
            raise ValueError("Detection label must match the collection plan.")
        folder = folder / label
    pictures = []
    seen = set()
    for path in photos(folder)[:limit]:
        raw = path.read_bytes()
        size, digest, _ = inspect_image(raw, seen)
        boxes = read_boxes(path, digest, size)
        if not boxes:
            raise ValueError(f"Missing verified boxes: {path.name}")
        pictures.append({"id": "img" + digest[:32], "img": base64.b64encode(raw).decode(), "rects": boxes})
    return {"class": label, "pictures": pictures}


def validate_detection(payload, label):
    if not isinstance(payload, dict) or payload.get("class", label) != label:
        raise ValueError("Detection dataset and requested class do not match.")
    pictures = payload.get("pictures")
    if not isinstance(pictures, list) or len(pictures) < 10:
        raise ValueError("Need at least 10 distinct labeled images.")
    seen, ids = set(), set()
    for pic in pictures:
        if not isinstance(pic, dict) or not isinstance(pic.get("id"), str) or not pic["id"] or pic["id"] in ids:
            raise ValueError("Expected unique picture IDs.")
        ids.add(pic["id"])
        raw = decode_image(pic.get("img"))
        size, _, _ = inspect_image(raw, seen)
        pic["img"] = base64.b64encode(raw).decode()
        pic["rects"] = check_boxes(pic.get("rects"), size)
        if not pic["rects"]:
            raise ValueError("Each detection image needs a verified box.")


def validate_classes(payload, minimum, seen=None):
    if not isinstance(payload, dict):
        raise ValueError("Invalid classification dataset.")
    labels, images = payload.get("classes"), payload.get("images")
    if (not isinstance(labels, list) or len(labels) < 2
            or not all(valid_name(label) and not label.isdigit() for label in labels)
            or len(set(labels)) != len(labels) or not isinstance(images, dict) or set(labels) != set(images)):
        raise ValueError("Provide at least two unique classes matching the image groups.")
    if seen is None:
        seen = set()
    for label in labels:
        if not isinstance(images[label], list) or len(images[label]) < minimum:
            raise ValueError(f"{label}: require at least {minimum} distinct images.")
        for text in images[label]:
            inspect_image(decode_image(text), seen)
    return seen
