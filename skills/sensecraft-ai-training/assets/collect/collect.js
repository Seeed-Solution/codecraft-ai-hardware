"use strict";

const BROWSER_CLASSIFY_DEVICES = new Set([32, 36, 37, 41, 53]);
const $ = id => document.getElementById(id);
const video = $("video");
const review = $("review");
const large = $("large");
const boxes = $("boxes");
let collection, current, preview, selectionRevision, busy = false, revision = 0;
let edits = [], drawing, saving = false, autoTrainStarted = false, training = false, connectionLost = false;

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
  const watcherTrain = task === "classification" && BROWSER_CLASSIFY_DEVICES.has(collection.device);
  $("hint").textContent = task === "detection" ? t("hintDetect")
    : watcherTrain ? `${t("hintClassify")} ${t("trainingAuto")}` : t("hintClassify");
  if (watcherTrain && collection.trained && !training) {
    const acc = collection.validation?.accuracy;
    notice(t("localReadyTitle"), acc == null ? t("localReady") : t("localReadyAcc", { acc: (acc * 100).toFixed(1) }), true);
  } else if (!training) {
    $("notice").hidden = true;
  }
  showAuth(collection.auth);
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
    $("cue").textContent = collection.live?.firmware ? t("firmwareRequired")
      : collection.live?.error ? t("deviceError") : cue ? t(cue) : t("waitDevicePicture");
  }
  if (!live && latest && $("latest").getAttribute("src") !== latest.url) {
    $("latest").src = latest.url;
  }
  video.hidden = !live;
  $("resolution").textContent = live ? `${video.videoWidth} × ${video.videoHeight}` : latest ? t("latestShot") : "";
  maybeStartCamera();

  $("groups").replaceChildren(...groups.map((group, index) => {
    const button = element("div", "", "group");
    button.setAttribute("aria-current", group === current ? "true" : "false");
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

// The page is a view, not controls: the camera starts by itself and the agent
// in chat starts/stops shooting (collect-record) and switches groups.
let cameraStarting = false;
async function maybeStartCamera() {
  if (collection?.source !== "computer" || video.srcObject || cameraStarting || review?.open) return;
  cameraStarting = true;
  try {
    video.srcObject = await navigator.mediaDevices.getUserMedia({ video: true, audio: false });
    video.srcObject.getVideoTracks()[0].onended = stopCamera;
    await video.play();
    render();
  } catch {
    stopCamera();
    error(t("cameraUnavailable"));
  } finally {
    cameraStarting = false;
  }
}
window.addEventListener("pagehide", stopCamera);
// Training runs right after the last photo; say so on the page so it never looks idle.
function notice(title, text, done = false) {
  $("notice").hidden = false;
  $("notice").classList.toggle("done", done);
  $("noticeTitle").textContent = title;
  $("training").textContent = text;
  $("noticeLink").hidden = !done;
}

// The agent starts the Device Flow; the page only shows its approval link.
function showAuth(url) {
  $("auth").hidden = !url;
  if (url) $("authLink").href = url;
}

async function runWatcherTrain() {
  stopCamera();
  training = true;
  const title = t("autoTrainingTitle");
  notice(title, t("checkingPhotos"));
  try {
    const validation = await trainWatcher(message => notice(title, message));
    notice(t("localReadyTitle"), t("savedLocally", { acc: (validation.accuracy * 100).toFixed(1) }), true);
    // After local training the user needs the live effect view; open it once.
    location.assign("/preview.html");
  } catch (err) {
    training = false;
    throw new Error(`${t("trainingFailed")} ${err.message}`);
  }
}

function maybeAutoTrain() {
  if (autoTrainStarted || busy || !BROWSER_CLASSIFY_DEVICES.has(collection?.device) || collection?.task !== "classification") return;
  if (collection.trained) return;
  const { groups, goal } = collection;
  if (groups.length < 2 || groups.some(group => group.photos.length < goal)) return;
  autoTrainStarted = true;
  run(runWatcherTrain);
}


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

// Computer source: shoot while the agent's collect-record is on, aimed at its group.
let cueIndex = 0, cueSkipped = 0, saveInFlight = false, lastShotAt = 0;
async function computerShoot() {
  const rec = collection?.recording;
  if (collection?.source !== "computer") return;
  if (!rec?.on || !video.srcObject || review?.open) {
    if (collection?.source === "computer") $("cue").hidden = true;
    return;
  }
  const group = collection.groups.find(item => item.name === rec.group) || current;
  if (!group || group.photos.length >= collection.goal) return;
  $("cue").hidden = false;
  $("cue").textContent = t(CUES[cueIndex % CUES.length]);
  $("status").textContent = `${group.photos.length} / ${collection.goal}`;
  if (saveInFlight || video.readyState < 2 || Date.now() - lastShotAt < 350) return;
  saveInFlight = true;
  lastShotAt = Date.now();
  const batch = { group: group.name, skipped: 0 };
  try {
    await save(batch, video, video.videoWidth, video.videoHeight);
    if (batch.skipped !== cueSkipped) {
      cueSkipped = batch.skipped;
      cueIndex++;
    } else if (group.photos.length && group.photos.length % 4 === 0) {
      cueIndex++;
    }
    await refresh();
  } catch (err) {
    error(err.message);
  } finally {
    saveInFlight = false;
  }
}
setInterval(computerShoot, 350);
$("latest").onload = () => {
  if (collection?.source !== "device") return;
  $("latest").hidden = false;
  $("standby").hidden = true;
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
  $("close").disabled = locked;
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
