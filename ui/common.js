export const { invoke } = window.__TAURI__.core;
export const listen = (name, run) => window.__TAURI__.event.listen(name, (event) => run(event.payload));

const ICONS = {
  plus: ["M12 5v14M5 12h14"],
  close: ["M6.5 6.5l11 11M17.5 6.5l-11 11"],
  minimize: ["M6 12h12"],
  next: ["M9.500 6l6 6-6 6"],
  copy: ["M9 9h10v10H9z", "M15 9V5H5v10h4"],
  back: ["M14.5 6l-6 6 6 6"],
  more: ["M12 5.5h.01M12 12h.01M12 18.5h.01"],
  play: ["M8.5 5.5v13l10.500-6.500z"],
  chart: ["M4.500 19.500h15", "M7 15.500v-4M12 15.500V5M17 15.500V8.500"],
  search: ["M10.5 4a6.5 6.5 0 1 0 0 13 6.5 6.5 0 0 0 0-13z", "M20 20l-4.800-4.800"],
  top: ["M12 20V9", "M6.500 14L12 8.500l5.500 5.500", "M5.500 4.500h13"],
  trash: ["M4.5 7h15M9 7V4.5h6V7M6.5 7l.8 12.5h9.4L17.5 7", "M10.3 11v5M13.7 11v5"],
  edit: ["M14.500 5.500l4 4L9 19l-4.800.800L5 15z", "M12.500 7.500l4 4"],
  key: ["M14.500 4a5.500 5.500 0 1 1-4.300 8.900L4 19.100V21h3v-2h2v-2h1.500l1.800-1.800", "M16 8.500h.01"],
  eye: ["M2.500 12S6 5.500 12 5.500 21.500 12 21.500 12 18 18.500 12 18.500 2.500 12 2.500 12z", "M12 9.200a2.800 2.800 0 1 0 0 5.600 2.800 2.800 0 0 0 0-5.600z"],
  hidden: ["M4 4.500l16 15", "M9.800 5.800A9.300 9.300 0 0 1 12 5.500c6 0 9.500 6.500 9.500 6.500a16 16 0 0 1-2.700 3.400M6.500 7.300A15.500 15.500 0 0 0 2.500 12S6 18.500 12 18.500a9.300 9.300 0 0 0 4.300-1.100"],
  tune: ["M4 7.500h8.500M17.500 7.500H20M4 16.500h2.500M11.500 16.500H20", "M15 5a2.500 2.500 0 1 0 0 5 2.500 2.500 0 0 0 0-5z", "M9 14a2.500 2.500 0 1 0 0 5 2.500 2.500 0 0 0 0-5z"],
  leave: ["M13.500 5H19v5.500", "M19 5l-8 8", "M16.500 14v5H5V7.500h5"],
  refresh: ["M19.500 12a7.500 7.500 0 1 1-2.200-5.300L19.500 9", "M19.500 4.500V9H15"],
};

export function icon(name) {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  svg.setAttribute("viewBox", "0 0 24 24");
  for (const d of ICONS[name]) {
    const path = document.createElementNS("http://www.w3.org/2000/svg", "path");
    path.setAttribute("d", d);
    svg.append(path);
  }
  if (name === "more") svg.style.strokeWidth = "2.6";
  return svg;
}

export function fillIcons(root = document) {
  for (const spot of root.querySelectorAll("[data-icon]")) {
    spot.prepend(icon(spot.dataset.icon));
    spot.removeAttribute("data-icon");
  }
}

export function el(tag, props = {}, ...children) {
  const node = document.createElement(tag);
  for (const [key, value] of Object.entries(props)) {
    if (key === "class") node.className = value;
    else if (key === "data") Object.assign(node.dataset, value);
    else node[key] = value;
  }
  node.append(...children.filter((child) => child !== null && child !== undefined && child !== false));
  return node;
}

const channels = (hex) => [1, 3, 5].map((at) => parseInt(hex.slice(at, at + 2), 16));
const toHex = (values) => "#" + values.map((v) => Math.round(v).toString(16).padStart(2, "0")).join("");

function light(hex) {
  const [r, g, b] = channels(hex).map((v) => (v / 255 <= 0.04045 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4));
  return 0.2126 * r + 0.7152 * g + 0.0722 * b;
}

export function contrast(a, b) {
  const [low, high] = [light(a), light(b)].sort((x, y) => x - y);
  return (high + 0.05) / (low + 0.05);
}

export function readable(hex, back) {
  for (let part = 0; part < 1; part += 0.05) {
    const mixed = toHex(channels(hex).map((v) => v + (255 - v) * part));
    if (contrast(mixed, back) >= 4.6) return mixed;
  }
  return "#ffffff";
}

export function dragBar(bar) {
  let from = null;
  bar.addEventListener("mousedown", (event) => {
    if (event.button === 0 && !event.target.closest("button")) from = { x: event.screenX, y: event.screenY };
  });
  addEventListener("mousemove", (event) => {
    if (!from) return;
    if (!(event.buttons & 1)) from = null;
    else if (Math.hypot(event.screenX - from.x, event.screenY - from.y) >= 3) {
      from = null;
      invoke("drag");
    }
  });
  addEventListener("mouseup", () => (from = null));
}

addEventListener("keydown", (event) => {
  const combo = event.ctrlKey && !event.altKey && ["r", "p", "g", "s", "o", "j"].includes(event.key.toLowerCase());
  if (combo || ["F3", "F5", "F7", "F12"].includes(event.key)) event.preventDefault();
});
addEventListener("contextmenu", (event) => {
  if (!event.target.closest("input, textarea")) event.preventDefault();
});
