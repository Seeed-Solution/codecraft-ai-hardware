"use strict";

const $ = id => document.getElementById(id);
const colors = ["#A770FD", "#439EF9", "#FCB33D", "#33D6A2"];
let collection, model, running = false, timer, stream;

function error(message) {
  $("error").hidden = !message;
  $("error").textContent = message || "";
}

function loadRuntime(name) {
  return new Promise((resolve, reject) => {
    const script = document.createElement("script");
    script.src = `/runtime/${name}`;
    script.onload = resolve;
    script.onerror = () => reject(new Error(`Could not load ${name}`));
    document.head.append(script);
  });
}

function renderScores(predictions) {
  const names = model.getClassLabels();
  $("scores").replaceChildren(...names.map((name, index) => {
    const hit = predictions.find(item => item.className === name) || { probability: 0 };
    const row = document.createElement("div");
    row.className = "score-row";
    const bar = document.createElement("div");
    bar.className = "score-bar";
    const fill = document.createElement("div");
    fill.className = "score-fill";
    fill.style.width = `${Math.round(hit.probability * 100)}%`;
    fill.style.background = colors[index % colors.length];
    fill.textContent = `${Math.round(hit.probability * 100)}%`;
    bar.append(fill);
    const label = document.createElement("span");
    label.textContent = name;
    row.append(bar, label);
    return row;
  }));
  const top = [...predictions].sort((a, b) => b.probability - a.probability)[0];
  $("top").textContent = top ? `${top.className} ${(top.probability * 100).toFixed(0)}%` : "";
}

function drawDetection(rects, width, height) {
  const canvas = $("overlay");
  canvas.hidden = false;
  canvas.width = width;
  canvas.height = height;
  const ctx = canvas.getContext("2d");
  ctx.clearRect(0, 0, width, height);
  ctx.strokeStyle = "#96f4d0";
  ctx.lineWidth = Math.max(2, width / 120);
  for (const box of rects || []) {
    ctx.strokeRect(box.x, box.y, box.width, box.height);
  }
}

async function classify(bitmap) {
  const size = model.getMetadata().imageSize || 224;
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = size;
  const side = Math.min(bitmap.width, bitmap.height);
  canvas.getContext("2d").drawImage(
    bitmap, (bitmap.width - side) / 2, (bitmap.height - side) / 2, side, side, 0, 0, size, size
  );
  return model.predict(canvas);
}

async function tick() {
  if (!running) return;
  try {
    let bitmap;
    if (collection.source === "computer") {
      if (!$("video").srcObject) {
        stream = await navigator.mediaDevices.getUserMedia({ video: true, audio: false });
        $("video").srcObject = stream;
        $("video").hidden = false;
        await $("video").play();
      }
      const video = $("video");
      if (video.readyState < 2) throw new Error("Waiting for camera…");
      bitmap = await createImageBitmap(video);
    } else if (collection.source === "device") {
      const response = await fetch("/device-frame");
      if (!response.ok) {
        const details = await response.json().catch(() => null);
        throw new Error(details?.error || "Device frame unavailable.");
      }
      const blob = await response.blob();
      const url = URL.createObjectURL(blob);
      $("frame").onload = () => URL.revokeObjectURL(url);
      $("frame").src = url;
      $("frame").hidden = false;
      $("video").hidden = true;
      bitmap = await createImageBitmap(blob);
    } else {
      throw new Error("Preview needs a computer camera or Watcher port.");
    }
    $("source").textContent = collection.source === "device" ? "Watcher camera" : "Computer camera";
    $("source").classList.add("live");
    if (collection.task === "classification" && model) {
      const predictions = await classify(bitmap);
      renderScores(predictions);
      $("overlay").hidden = true;
    } else if (collection.task === "detection") {
      // Local detection models run on-device after conversion; show guide boxes from the latest labeled photo if any.
      const photo = collection.groups[0]?.photos?.at(-1);
      drawDetection(photo?.rects || [], bitmap.width, bitmap.height);
      $("scores").replaceChildren();
      $("top").textContent = photo?.rects?.length ? `${photo.rects.length} saved box(es)` : "No local boxes";
    }
    bitmap.close();
    error("");
  } catch (err) {
    error(err.message);
  }
  if (running) timer = setTimeout(tick, collection.source === "device" ? 700 : 80);
}

async function start() {
  const response = await fetch("/collection");
  collection = await response.json();
  if (!response.ok) throw new Error(collection.error || "Cannot read collection.");
  if (collection.task === "classification") {
    if (!collection.trained) throw new Error("Train the Watcher classifier first.");
    if (!window.tf) await loadRuntime("tf.min.js");
    if (!window.tmImage) await loadRuntime("teachablemachine-image.min.js");
    await tf.setBackend("cpu");
    await tf.ready();
    model = await tmImage.load(`${location.origin}/preview/model.json`, `${location.origin}/preview/metadata.json`);
    renderScores(model.getClassLabels().map(name => ({ className: name, probability: 0 })));
  }
  running = true;
  $("toggle").textContent = "Stop preview";
  $("toggle").disabled = false;
  tick();
}

function stop() {
  running = false;
  clearTimeout(timer);
  stream?.getTracks().forEach(track => track.stop());
  stream = null;
  $("video").srcObject = null;
  $("video").hidden = true;
  $("source").classList.remove("live");
  $("source").textContent = "Idle";
  $("toggle").textContent = "Start preview";
  model?.dispose?.();
  model = null;
}

$("toggle").onclick = async () => {
  $("toggle").disabled = true;
  error("");
  try {
    if (running) stop();
    else await start();
  } catch (err) {
    stop();
    error(err.message);
  } finally {
    $("toggle").disabled = false;
  }
};

window.addEventListener("pagehide", stop);
start().catch(err => {
  error(err.message);
  $("toggle").disabled = false;
});
