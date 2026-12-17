"use strict";

const $ = id => document.getElementById(id);
const video = $("video");
const review = $("review");
const large = $("large");
const boxes = $("boxes");
let collection, current, preview, selectionRevision, busy = false, revision = 0;
let edits = [], drawing, saving = false, autoTrainStarted = false, savedLocally = false, connectionLost = false;

function element(tag, text, className = "") {
  const node = document.createElement(tag);
  node.className = className;
  node.textContent = text;
  return node;
}

function image(photo) {
  const img = new Image();
  img.alt = "";
  img.loading = "lazy";
  img.src = photo.url;
  return img;
}

function error(message) {
  $("error").hidden = !message;
  $("error").textContent = message;
}

function boxCount(n) {
  return plural("boxes", n);
}

function render() {
  const { groups, goal, source, task } = collection;
  const total = groups.reduce((n, group) => n + group.photos.length, 0);
  const webcam = source === "computer";
  const live = Boolean(video.srcObject);
  const latest = current.photos.at(-1);
  $("total").textContent = total;
  $("add").hidden = task === "detection";
  $("hint").textContent = task === "detection"
    ? t("hintDetect")
    : t("hintClassify");
  const watcherTrain = task === "classification" && collection.device === 37;
  $("watcher").hidden = !watcherTrain;
  $("train").disabled = busy || !watcherTrain || groups.length < 2 ||
    groups.some(group => group.photos.length < 2);
  $("train").textContent = t(collection.trained ? "retrainWatcher" : "trainWatcher");
  $("export").disabled = busy || !total;
  if (watcherTrain && collection.trained && !savedLocally) {
    const acc = collection.validation?.accuracy;
    $("training").textContent = acc == null
      ? t("localReady")
      : t("localReadyAcc", { acc: (acc * 100).toFixed(1) });
  }
  maybeAutoTrain();
  $("source").textContent = t({ computer: "srcComputer", device: "srcDevice", files: "srcFiles" }[source]);
  $("source").classList.toggle("live", live);
  const deviceLive = source === "device" && $("latest").src.includes("/live.jpg");
  $("standby").hidden = live || deviceLive || Boolean(latest);
  $("message").textContent = t({ computer: "msgComputer", device: "msgDevice", files: "msgFiles" }[source]);
  $("latest").hidden = live || !(deviceLive || latest);
  if (source === "device") {
    $("cue").hidden = false;
    // The server sends cue keys; its device errors are technical, so show a translated hint.
    const cue = collection.live?.cue;
    $("cue").textContent = collection.live?.error ? t("deviceError") : cue ? t(cue) : t("waitDevicePicture");
  }
  $("record").hidden = source !== "device";
  $("record").textContent = t(collection.live?.recording ? "stopShooting" : "keepShooting");
  $("record").disabled = busy;
  if (!live && latest && $("latest").getAttribute("src") !== latest.url) {
    $("latest").src = latest.url;
  }
  video.hidden = !live;
  $("resolution").textContent = live ? `${video.videoWidth} × ${video.videoHeight}` : latest ? t("latestShot") : "";
  $("start").hidden = !webcam || live;
  for (const id of ["stop", "burst", "shot"]) $(id).hidden = !live;
  for (const id of ["start", "burst", "shot", "import", "add"]) $(id).disabled = busy;

  $("groups").replaceChildren(...groups.map((group, index) => {
    const button = element("button", "", "group");
    button.setAttribute("aria-pressed", group === current);
    button.disabled = busy;
    const n = group.photos.length;
    const info = element("div", "");
    const row = element("div", "", "row");
    row.append(element("strong", group.name), element("small", `${n} / ${goal}`));
    const progress = document.createElement("progress");
    progress.max = goal;
    progress.value = n;
    progress.setAttribute("aria-label", group.name);
    info.append(row, progress);
    button.append(n ? image(group.photos.at(-1)) : element("span", String(index + 1).padStart(2, "0"), "index"), info);
    button.onclick = () => {
      current = group;
      render();
      $("groups").children[index].focus({ preventScroll: true });
    };
    return button;
  }));

  $("groupName").textContent = current.name;
  $("count").textContent = plural("photos", current.photos.length);
  if (task === "detection") {
    const labeled = current.photos.filter(photo => photo.rects.length).length;
    $("count").textContent += t("labeled", { n: labeled });
  }
  $("empty").hidden = current.photos.length > 0;
  $("photos").replaceChildren(...current.photos.map((photo, i) => {
    const button = element("button", "", "photo");
    button.disabled = busy;
    let label = t("reviewPhotoN", { n: i + 1 });
    button.append(image(photo), element("span", String(i + 1).padStart(3, "0")));
    if (task === "detection") {
      const n = photo.rects.length;
      const badge = n ? boxCount(n) : t("unlabeled");
      button.append(element("span", badge, n ? "badge labeled" : "badge"));
      label += `, ${badge}`;
    }
    button.setAttribute("aria-label", label);
    button.onclick = () => showPhoto(i);
    return button;
  }).reverse());
}

// Apply a remote choice once, after any active batch. Local choices then stick.
function followSelection() {
  const { selection, groups } = collection;
  if (!selection || selection.revision === selectionRevision) return;
  const selected = groups.find(group => group.name === selection.group);
  if (selected) {
    current = selected;
    selectionRevision = selection.revision;
  }
}

// Watch the agreed folders for new device frames without interrupting a review.
async function refresh(select) {
  const request = ++revision;
  const response = await fetch("/collection");
  if (!response.ok) {
    const details = await response.json().catch(() => null);
    throw new Error(serverError(details, "cannotRead"));
  }
  const next = await response.json();
  if (request !== revision || review.open) return;
  if (connectionLost) {
    connectionLost = false;
    error("");
  }
  if (JSON.stringify(next) === JSON.stringify(collection)) return;
  if (JSON.stringify(next.groups) !== JSON.stringify(collection?.groups)) {
    $("training").textContent = t("needGroups");
  }
  collection = next;
  current = next.groups.find(group => group.name === (select ?? current?.name)) || next.groups[0];
  if (!busy) followSelection();
  if (next.source !== "computer" && video.srcObject) return stopCamera();
  render();
}

async function post(path, body, headers) {
  const response = await fetch(path, { method: "POST", body, headers });
  if (response.status === 200) return;
  const details = await response.json().catch(() => null);
  if (response.status === 409 && path.startsWith("/capture/")) {
    return t("duplicate");
  }
  throw new Error(serverError(details, path === "/group" ? "groupNameError" : "saveError"));
}

async function run(action) {
  if (busy) return;
  busy = true;
  revision++;
  error("");
  render();
  try {
    await action({ group: current.name, skipped: 0 });
  } catch (err) {
    error(err.message);
  } finally {
    busy = false;
    followSelection();
    $("status").textContent = "";
    render();
  }
}

function stopCamera() {
  video.srcObject?.getTracks().forEach(track => track.stop());
  video.srcObject = null;
  if (collection) render();
}

$("start").onclick = () => run(async () => {
  if (collection.source !== "computer") return;
  try {
    video.srcObject = await navigator.mediaDevices.getUserMedia({ video: true, audio: false });
    video.srcObject.getVideoTracks()[0].onended = stopCamera;
    await video.play();
  } catch {
    stopCamera();
    throw new Error(t("cameraUnavailable"));
  }
});
$("stop").onclick = () => {
  stopBurst = true;
  stopCamera();
};
window.addEventListener("pagehide", stopCamera);
async function runWatcherTrain() {
  stopCamera();
  const output = $("training");
  try {
    const validation = await trainWatcher(message => { output.textContent = message; });
    savedLocally = true;
    output.textContent = t("savedLocally", { acc: (validation.accuracy * 100).toFixed(1) });
    // After local training the user needs the live effect view; open it once.
    location.assign("/preview.html");
  } catch (err) {
    output.textContent = t("trainingFailed");
    throw err;
  }
}

function maybeAutoTrain() {
  if (autoTrainStarted || busy || collection?.device !== 37 || collection?.task !== "classification") return;
  if (collection.trained) return;
  const { groups, goal } = collection;
  if (groups.length < 2 || groups.some(group => group.photos.length < goal)) return;
  autoTrainStarted = true;
  run(runWatcherTrain);
}

$("train").onclick = () => run(runWatcherTrain);

// Camera and file input share the same JPEG format and local group folders.
async function save(batch, frame, width, height) {
  if (!width || !height) throw new Error(t("noImage"));
  const canvas = document.createElement("canvas");
  canvas.width = width;
  canvas.height = height;
  canvas.getContext("2d").drawImage(frame, 0, 0);
  const jpeg = await new Promise(resolve => canvas.toBlob(resolve, "image/jpeg", 0.94));
  if (!jpeg) throw new Error(t("encodeFailed"));
  const duplicate = await post(`/capture/${encodeURIComponent(batch.group)}`, jpeg);
  if (duplicate) {
    batch.skipped++;
    error(`${plural("skipped", batch.skipped)} ${duplicate}`);
  }
}

const CUES = ["cue0", "cue1", "cue2", "cue3", "cue4", "cue5", "cue6", "cue7"];
let stopBurst = false;

function capture(count) {
  return run(async batch => {
    for (let i = 0; i < count && video.srcObject; i++) {
      if (video.readyState < 2) throw new Error(t("waitPreview"));
      $("status").textContent = `${i + 1} / ${count}`;
      await save(batch, video, video.videoWidth, video.videoHeight);
      await refresh();
      if (i + 1 < count) await new Promise(resolve => setTimeout(resolve, 250));
    }
  });
}

function keepShooting() {
  return run(async batch => {
    stopBurst = false;
    let cue = 0;
    let skipped = 0;
    $("cue").hidden = false;
    while (video.srcObject && !stopBurst && current.photos.length < collection.goal) {
      if (video.readyState < 2) throw new Error(t("waitPreview"));
      $("cue").textContent = t(CUES[cue % CUES.length]);
      $("status").textContent = `${current.photos.length} / ${collection.goal}`;
      await save(batch, video, video.videoWidth, video.videoHeight);
      if (batch.skipped !== skipped) {
        skipped = batch.skipped;
        cue++;
      } else if (current.photos.length && current.photos.length % 4 === 0) {
        cue++;
      }
      await refresh();
      await new Promise(resolve => setTimeout(resolve, 350));
    }
    if (collection.source !== "device") $("cue").hidden = true;
  });
}
$("shot").onclick = () => capture(1);
$("burst").onclick = () => keepShooting();
$("record").onclick = async () => {
  try {
    await post("/record", collection.live?.recording ? "off" : "on");
    await refresh();
  } catch (err) {
    error(err.message);
  }
};
$("latest").onload = () => {
  if (collection?.source !== "device") return;
  $("latest").hidden = false;
  $("standby").hidden = true;
};
$("import").onclick = () => $("files").click();
$("files").onchange = () => run(async batch => {
  const files = Array.from($("files").files);
  $("files").value = "";
  for (const [i, file] of files.entries()) {
    $("status").textContent = t("importing", { i: i + 1, n: files.length });
    const bitmap = await createImageBitmap(file);
    try {
      await save(batch, bitmap, bitmap.width, bitmap.height);
    } finally {
      bitmap.close();
    }
  }
  await refresh();
});
$("add").onclick = () => {
  const name = prompt(t("groupName"))?.trim();
  if (name) run(async () => {
    await post("/group", name);
    await refresh(name);
  });
};
$("export").onclick = () => {
  const link = document.createElement("a");
  link.href = "/sensecraft-dataset.zip";
  link.download = "sensecraft-dataset.zip";
  link.click();
};

// Each edit keeps the previous list intact, so Clear can also be undone.
function hasChanges() {
  return edits.length > 1 && JSON.stringify(edits[0]) !== JSON.stringify(edits.at(-1));
}

function updateReview() {
  const rects = edits.at(-1);
  const locked = saving || Boolean(drawing);
  const changed = hasChanges();
  $("prev").disabled = locked || preview === 0;
  $("next").disabled = locked || preview === current.photos.length - 1;
  $("close").disabled = $("remove").disabled = locked;
  $("undo").disabled = locked || edits.length === 1;
  $("save").disabled = locked || !changed;
  $("clear").disabled = locked || !rects.length || !large.naturalWidth;
  $("boxCount").textContent = boxCount(rects.length) +
    (saving ? t("saving") : changed ? t("unsaved") : "");
}

function box({ x, y, width, height }) {
  const rect = document.createElementNS(boxes.namespaceURI, "rect");
  rect.setAttribute("x", x);
  rect.setAttribute("y", y);
  rect.setAttribute("width", width);
  rect.setAttribute("height", height);
  return rect;
}

function redraw() {
  boxes.replaceChildren(...edits.at(-1).map(box));
  $("reviewError").textContent = "";
  updateReview();
}

// The overlay covers only the image. Round and clamp both endpoints before
// subtraction, including when a captured pointer leaves the image.
function point(event) {
  const bounds = boxes.getBoundingClientRect();
  const pixel = (offset, size, limit) => Math.max(0, Math.min(limit, Math.round(offset * limit / size)));
  return {
    x: pixel(event.clientX - bounds.left, bounds.width, large.naturalWidth),
    y: pixel(event.clientY - bounds.top, bounds.height, large.naturalHeight)
  };
}

function rectangle(event) {
  const { x, y } = point(event);
  return {
    x: Math.min(x, drawing.x), y: Math.min(y, drawing.y),
    width: Math.abs(x - drawing.x), height: Math.abs(y - drawing.y)
  };
}

function fitsPhoto({ x, y, width, height }) {
  return [x, y, width, height].every(Number.isInteger) &&
    x >= 0 && y >= 0 && width > 0 && height > 0 &&
    x + width <= large.naturalWidth && y + height <= large.naturalHeight;
}

boxes.onpointerdown = event => {
  if (saving || drawing || event.button !== 0 || !event.isPrimary || !large.complete || !large.naturalWidth) return;
  boxes.setPointerCapture(event.pointerId);
  drawing = { ...point(event), id: event.pointerId };
  boxes.append(box(rectangle(event)));
  updateReview();
};
boxes.onpointermove = event => {
  if (drawing?.id === event.pointerId) boxes.lastChild.replaceWith(box(rectangle(event)));
};
boxes.onpointerup = event => {
  if (drawing?.id !== event.pointerId) return;
  const rect = rectangle(event);
  if (fitsPhoto(rect)) edits.push([...edits.at(-1), rect]);
  drawing = null;
  redraw();
};
boxes.onpointercancel = boxes.onlostpointercapture = event => {
  if (drawing?.id !== event.pointerId) return;
  drawing = null;
  redraw();
};
$("undo").onclick = () => {
  edits.pop();
  redraw();
};
$("clear").onclick = () => {
  edits.push([]);
  redraw();
};
$("save").onclick = async () => {
  const photo = current.photos[preview];
  const rects = edits.at(-1);
  if (!rects.every(fitsPhoto)) {
    $("reviewError").textContent = t("boxesDontFit");
    return;
  }
  saving = true;
  updateReview();
  $("reviewError").textContent = "";
  try {
    const body = JSON.stringify({ url: photo.url, rects });
    await post("/annotations", body, { "Content-Type": "application/json" });
    photo.rects = rects;
    edits = [rects];
    render();
  } catch (err) {
    $("reviewError").textContent = err.message;
  } finally {
    saving = false;
    updateReview();
  }
};

function canLeave() {
  return !saving && !drawing && (!hasChanges() || confirm(t("discardBoxes")));
}

function showPhoto(index) {
  const photo = current.photos[index];
  if (!photo || busy || (review.open && !canLeave())) return;
  revision++; // Ignore any poll started before the review, even after it closes.
  preview = index;
  const detection = collection.task === "detection";
  review.classList.toggle("detection", detection);
  $("annotations").hidden = !detection;
  $("caption").textContent = `${current.name} · ${index + 1} / ${current.photos.length}`;
  $("remove").hidden = !photo.removable;
  edits = [detection ? photo.rects : []];
  $("reviewError").textContent = "";
  boxes.replaceChildren();
  large.removeAttribute("src");
  large.src = photo.url;
  updateReview();
  if (!review.open) review.showModal();
}
large.onload = () => {
  $("frame").style.setProperty("--ratio", large.naturalWidth / large.naturalHeight);
  boxes.setAttribute("viewBox", `0 0 ${large.naturalWidth} ${large.naturalHeight}`);
  redraw();
};
large.onerror = () => {
  $("reviewError").textContent = t("loadPhotoFailed");
};
$("prev").onclick = () => showPhoto(preview - 1);
$("next").onclick = () => showPhoto(preview + 1);
$("close").onclick = () => {
  if (canLeave()) review.close();
};
review.oncancel = event => {
  if (!canLeave()) event.preventDefault();
};
window.addEventListener("beforeunload", event => {
  if (review.open && (hasChanges() || drawing)) {
    event.preventDefault();
    event.returnValue = true;
  }
});
review.onkeydown = event => {
  if (event.key === "ArrowLeft") showPhoto(preview - 1);
  if (event.key === "ArrowRight") showPhoto(preview + 1);
};
$("remove").onclick = () => {
  const message = t(hasChanges() ? "removeDiscard" : "removeConfirm");
  if (!confirm(message)) return;
  const url = current.photos[preview].url;
  review.close();
  run(async () => {
    await post("/remove", url);
    await refresh();
  });
};

function watchLive() {
  if (collection?.source === "device" && !review.open) $("latest").src = `/live.jpg?v=${Date.now()}`;
  setTimeout(watchLive, 400);
}
watchLive();

async function watch() {
  if (!busy && !review.open && !document.hidden) {
    try {
      await refresh();
    } catch (err) {
      error(t("connectionLost", { msg: err.message }));
      connectionLost = true;
    }
  }
  setTimeout(watch, 2000);
}
watch();
