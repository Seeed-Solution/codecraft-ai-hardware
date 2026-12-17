"use strict";

// Shows what the deployed model reports from the device (served by `device-preview`).
const $ = id => document.getElementById(id);
const view = $("view");
const colors = ["#7dffe2", "#7ec8ff", "#ffd27a", "#d7b4ff", "#ff9fb2", "#b8f28c"];
const levels = [];
let seq = -1, frame = null;

function error(message) {
  $("error").hidden = !message;
  $("error").textContent = message || "";
}

// SSCMA scores are 0-100; sound firmware may report 0-1.
const ratio = value => Math.max(0, Math.min(1, Number(value) > 1 ? Number(value) / 100 : Number(value) || 0));
const label = (labels, index) => labels[index] ?? `#${index}`;

function fit(width, height) {
  view.width = view.clientWidth || 720;
  view.height = view.clientHeight || 720;
  const scale = Math.min(view.width / width, view.height / height);
  return { scale, x: (view.width - width * scale) / 2, y: (view.height - height * scale) / 2 };
}

function paintImage(state) {
  const ctx = view.getContext("2d");
  const box = fit(frame?.width || 1, frame?.height || 1);
  ctx.fillStyle = "#07141a";
  ctx.fillRect(0, 0, view.width, view.height);
  if (!frame) return;
  ctx.drawImage(frame, box.x, box.y, frame.width * box.scale, frame.height * box.scale);
  // Boxes are [cx, cy, w, h, score, target] in image pixels (Console drawImgFn centers them).
  ctx.lineWidth = 3;
  ctx.font = "600 14px system-ui, sans-serif";
  for (const [cx, cy, w, h, score, target] of state.boxes || []) {
    const color = colors[target % colors.length];
    const x = box.x + (cx - w / 2) * box.scale;
    const y = box.y + (cy - h / 2) * box.scale;
    ctx.strokeStyle = color;
    ctx.strokeRect(x, y, w * box.scale, h * box.scale);
    const text = `${label(state.labels, target)} ${Math.round(ratio(score) * 100)}%`;
    ctx.fillStyle = color;
    ctx.fillRect(x, Math.max(0, y - 22), ctx.measureText(text).width + 12, 22);
    ctx.fillStyle = "#07141a";
    ctx.fillText(text, x + 6, Math.max(15, y - 6));
  }
}

function paintLevel() {
  const ctx = view.getContext("2d");
  fit(1, 1);
  ctx.fillStyle = "#07141a";
  ctx.fillRect(0, 0, view.width, view.height);
  const mid = view.height / 2;
  const step = view.width / 120;
  ctx.fillStyle = "#7dffe2";
  levels.forEach((level, i) => {
    const h = Math.max(2, Math.min(1, level) * view.height * 0.8);
    ctx.fillRect(view.width - (levels.length - i) * step, mid - h / 2, Math.max(1, step - 2), h);
  });
}

function renderScores(state) {
  const best = new Map();
  if (state.task === "audio") {
    for (const [index, score] of state.scores || []) best.set(index, Math.max(best.get(index) || 0, ratio(score)));
  } else {
    for (const [score, target] of state.classes || []) best.set(target, Math.max(best.get(target) || 0, ratio(score)));
    for (const item of state.boxes || []) best.set(item[5], Math.max(best.get(item[5]) || 0, ratio(item[4])));
  }
  const names = state.labels.length ? state.labels.map((_, i) => i) : [...best.keys()];
  const ranked = names.map(index => ({ index, value: best.get(index) || 0 })).sort((a, b) => b.value - a.value);
  $("scores").replaceChildren(...ranked.map(item => {
    const row = document.createElement("div");
    row.className = "hud-row";
    const fill = document.createElement("i");
    fill.style.width = `${Math.round(item.value * 100)}%`;
    fill.style.background = colors[item.index % colors.length];
    const name = document.createElement("b");
    name.textContent = label(state.labels, item.index);
    const value = document.createElement("span");
    value.textContent = `${Math.round(item.value * 100)}%`;
    row.append(name, fill, value);
    return row;
  }));
  const top = ranked[0];
  $("top").textContent = top && top.value > 0 ? `${label(state.labels, top.index)}  ${Math.round(top.value * 100)}%`
    : state.task === "audio" && state.below ? t("noTargetSound") : "";
}

async function loadFrame() {
  const response = await fetch(`/frame.jpg?v=${Date.now()}`);
  if (!response.ok) return;
  const bitmap = await createImageBitmap(await response.blob());
  frame?.close();
  frame = bitmap;
}

async function tick() {
  try {
    const response = await fetch("/state");
    const state = await response.json();
    $("device").textContent = state.device || "";
    $("hint").textContent = t(state.task === "audio" ? "deviceTestSoundHint" : "deviceTestImageHint");
    if (state.firmware) {
      error(t("firmwareRequired"));
    } else if (state.error) {
      error(t("deviceTestError"));
    } else {
      error("");
    }
    $("source").classList.toggle("live", state.seq > 0 && !state.error);
    $("source").textContent = t(state.seq > 0 && !state.error ? "deviceRunning" : "linking");
    if (state.seq !== seq) {
      seq = state.seq;
      if (state.task === "audio") {
        levels.push(state.level || 0);
        levels.splice(0, Math.max(0, levels.length - 120));
        paintLevel();
      } else {
        if (state.image) await loadFrame();
        paintImage(state);
      }
      renderScores(state);
    }
  } catch (err) {
    error(t("deviceTestClosed"));
  }
  setTimeout(tick, 250);
}

tick();
