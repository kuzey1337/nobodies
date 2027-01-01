import { contrast, dragBar, el, fillIcons, icon, invoke, listen, readable } from "./common.js";

const $ = (id) => document.getElementById(id);
const rows = $("rows");
const search = $("search");
const menu = $("menu");
const form = $("form");
const calm = matchMedia("(prefers-reduced-motion: reduce)");
const EASE = "cubic-bezier(0.22, 1, 0.36, 1)";

const TIERS = ["iron", "bronze", "silver", "gold", "platinum", "emerald", "diamond", "master", "grandmaster", "challenger"];
const DIVISIONS = ["IV", "III", "II", "I"];
const THEMES = { night: "Night", black: "Black", slate: "Slate", plum: "Plum", forest: "Forest", ember: "Ember" };
const ACCENTS = { Purple: "#bb9af7", Blue: "#7aa2f7", Cyan: "#7dcfff", Teal: "#73daca", Green: "#9ece6a", Yellow: "#e0af68", Orange: "#ff9e64", Red: "#f7768e", Pink: "#f49ac1" };
const DEFAULT_ICON = 29;
const FIND_FROM = 7;
const DIAMOND = TIERS.indexOf("diamond");
const switches = $("options").querySelectorAll("[role=switch]");
const wait = $("accept-wait");

let data = null;
let shown = [];
let picked = -1;
let editing = null;
let toastTimer = 0;
let drag = null;
let droppedAt = -1000;
let keys = [];
let language = "";
let words = {};
const art = new Map();
const cards = new Map();
const turkish = await invoke("turkish");
const fixed = fixedTexts();

fillIcons();

function t(text, ...parts) {
  return (words[text] ?? text).replace(/\{(\d)\}/g, (blank, n) => parts[n] ?? blank);
}

function fixedTexts() {
  const found = [];
  const walk = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT | NodeFilter.SHOW_ELEMENT);
  for (let node = walk.nextNode(); node; node = walk.nextNode()) {
    for (const key of node.nodeType === Node.TEXT_NODE ? ["data"] : ["title", "placeholder", "ariaLabel"]) {
      if (node[key]?.trim()) found.push([node, key, node[key]]);
    }
  }
  return found;
}

function relabel() {
  language = data.settings.language;
  words = language === "tr" ? turkish : {};
  document.documentElement.lang = language;
  for (const [node, key, text] of fixed) node[key] = t(text);
  if (document.body.dataset.view === "settings") say($("heading"), t("Settings"));
  cards.clear();
  for (const id of ["rows", "themes", "accents"]) $(id).replaceChildren();
  buildSettings();
}

const still = () => calm.matches || !data.settings.motion;
const animate = (node, frames, duration = 380) => (still() ? null : node.animate(frames, { duration, easing: EASE }));

const say = (node, text) => {
  if (node.textContent !== text) node.textContent = text;
};

async function picture(img, command, args) {
  const key = command + JSON.stringify(args);
  if (img.dataset.art === key) return;
  img.dataset.art = key;
  if (!art.has(key)) art.set(key, invoke(command, args).catch(() => null));
  const url = await art.get(key);
  if (!url) {
    art.delete(key);
    if (img.dataset.art === key) img.dataset.art = "";
    return;
  }
  if (img.dataset.art !== key) return;
  img.src = url;
  await img.decode().catch(() => {});
  img.style.visibility = "";
  animate(img, { opacity: [0.2, 1] });
}

const proper = (tier) => tier[0] + tier.slice(1).toLowerCase();
const rankName = (rank) => [proper(rank.tier), rank.division].filter(Boolean).join(" ");

function strength(rank) {
  if (!rank?.tier) return -1;
  const tier = TIERS.indexOf(rank.tier.toLowerCase());
  return (tier >= 7 ? 2800 : tier * 400 + DIVISIONS.indexOf(rank.division) * 100) + rank.lp + (tier >= 7 ? tier * 0.1 : 0);
}

const decays = (rank) => TIERS.indexOf(rank?.tier?.toLowerCase()) >= DIAMOND;
const decayText = (days) => t(days === 0 ? "Decays today" : days === 1 ? "Decay in 1 day" : "Decay in {0} days", days);

function games({ wins, losses }) {
  if (losses) return t("{0}W {1}L  {2}%", wins, losses, Math.round((wins / (wins + losses)) * 100));
  return wins ? t("{0} wins", wins) : "";
}

const isOpen = (account) => data.live.league && data.live.active === account.id;
const canOpen = (account) => account.ready || account.login;

function rankLine(account) {
  const { busy, queue } = data.live;
  if (busy?.id === account.id) return { text: t(busy.step), warn: busy.hand };
  if (queue.includes(account.id)) return { text: t("Waiting") };
  if (account.problem) return { text: t(account.problem), warn: true };
  if (account.missing) return { text: t("Not found in this region"), warn: true };
  if (account.solo) {
    const { decay, ...rank } = account.solo;
    return { rank };
  }
  return { text: account.name && account.login ? account.login : "" };
}

function card(id) {
  const part = (tag, name) => el(tag, { class: name });
  const at = {
    img: el("img", { alt: "", draggable: false }),
    level: part("span", "level"),
    name: el("span"),
    region: el("small"),
    rank: part("p", "rank"),
    decay: part("span", "decay"),
    note: part("span", "said"),
    state: part("span", "state"),
  };
  at.img.style.visibility = "hidden";
  const mine = () => data.accounts.find((account) => account.id === id);
  const button = (name, title, children, run) =>
    el(
      "button",
      {
        class: name,
        title,
        onclick: (event) => {
          event.stopPropagation();
          run(event.currentTarget);
        },
      },
      ...children,
    );
  at.face = el("div", { class: "face" }, at.img, icon("play"), part("span", "turn"), at.level);
  at.row = el(
    "div",
    { class: "row", onclick: () => performance.now() - droppedAt > 80 && start(mine()) },
    part("span", "grip"),
    at.face,
    el("div", { class: "who" }, el("h2", {}, at.name, at.region), at.rank, el("p", { class: "note" }, at.decay, at.note)),
    el(
      "div",
      { class: "end" },
      at.state,
      button("pill graphs", t("Open League of Graphs"), [icon("chart"), el("span", {}, "Graphs")], () => invoke("profile", { id })),
      button("pill stop", "", [t("Cancel")], () => invoke("cancel")),
      button("tool more", t("More"), [icon("more")], (self) => showMenu(mine(), self)),
    ),
  );
  at.row.dataset.id = id;
  return at;
}

function drawRank(at, account) {
  const line = rankLine(account);
  const key = JSON.stringify(line);
  if (at.line === key) return;
  const first = at.line === undefined;
  at.line = key;
  if (line.rank) {
    const { rank } = line;
    const crest = el("img", { alt: "", draggable: false });
    crest.style.visibility = "hidden";
    picture(crest, "crest", { tier: rank.tier || "unranked" });
    at.rank.dataset.tier = rank.tier.toLowerCase();
    at.rank.replaceChildren(crest, el("b", {}, rank.tier ? rankName(rank) : t("Unranked")));
    if (rank.tier) at.rank.append(el("span", { class: "lp" }, `${rank.lp} LP`), el("span", { class: "games" }, games(rank)));
  } else {
    at.rank.dataset.tier = "";
    at.rank.replaceChildren(el("span", { class: line.warn ? "warn" : "", title: line.warn ? line.text : "" }, line.text));
  }
  if (!first) animate(at.rank, { opacity: [0, 1], transform: ["translateY(5px)", "none"] });
}

function drawDecay(node, { solo, decay }) {
  const known = decay != null;
  say(node, !data.settings.decay || !decays(solo) ? "" : known ? decayText(decay) : t("Decay ?"));
  node.classList.toggle("soon", known && decay <= 3);
  node.classList.toggle("late", known && decay <= 1);
  node.title = known ? "" : t("LoL tells this only for the open account. Open it once to see the days");
}

function drawCard(at, account, index) {
  const { busy, queue } = data.live;
  const mine = busy?.id === account.id;
  const flags = {
    on: index === picked,
    open: isOpen(account),
    busy: mine,
    hand: mine && busy.hand,
    still: busy && !mine,
    nameless: !account.name,
  };
  for (const [name, on] of Object.entries(flags)) at.row.classList.toggle(name, Boolean(on));
  at.face.classList.toggle("unknown", !account.icon);
  picture(at.img, "icon", { id: account.icon ?? DEFAULT_ICON });
  say(at.level, account.level ? String(account.level) : "");
  const name = account.name || account.login || t("New account");
  const title = JSON.stringify([name, account.tag]);
  if (at.title !== title) {
    at.name.replaceChildren(name, ...(account.tag ? [el("i", {}, ` #${account.tag}`)] : []));
    if (at.title !== undefined) animate(at.name, { opacity: [0, 1] });
    at.title = title;
  }
  say(at.region, account.name ? account.region.toUpperCase() : "");
  say(at.note, account.note);
  drawDecay(at.decay, account);
  say(at.state, mine || queue.includes(account.id) ? "" : isOpen(account) ? t("Open") : canOpen(account) ? "" : t("Sign in"));
  at.row.title = account.flex?.tier ? [`Flex: ${rankName(account.flex)}`, `${account.flex.lp} LP`, data.settings.decay && account.flexDecay != null && decayText(account.flexDecay).toLowerCase()].filter(Boolean).join(", ") : "";
  drawRank(at, account);
}

function place() {
  const before = new Map([...rows.children].map((node) => [node, node.getBoundingClientRect().top]));
  settle();
  const wanted = shown.map((account, index) => {
    if (!cards.has(account.id)) cards.set(account.id, card(account.id));
    const at = cards.get(account.id);
    drawCard(at, account, index);
    return at.row;
  });
  for (const node of [...rows.children]) {
    if (wanted.includes(node) || node.classList.contains("gone")) continue;
    cards.delete(node.dataset.id);
    leave(node);
  }
  const live = [...rows.children].filter((node) => !node.classList.contains("gone"));
  if (wanted.some((node, index) => live[index] !== node)) {
    const top = rows.scrollTop;
    rows.append(...wanted);
    rows.scrollTop = top;
  }
  let fresh = 0;
  for (const node of wanted) {
    const old = before.get(node);
    if (old === undefined) {
      const run = animate(node, { opacity: [0, 1], transform: ["translateY(14px)", "none"] }, 420);
      run?.effect.updateTiming({ delay: Math.min(fresh++, 9) * 35, fill: "backwards" });
      continue;
    }
    const move = old - node.getBoundingClientRect().top;
    if (Math.abs(move) > 1) animate(node, { transform: [`translateY(${move}px)`, "none"] }, 480);
  }
}

function leave(node) {
  const { offsetTop: top, offsetWidth: width } = node;
  const run = animate(node, { opacity: [1, 0], transform: ["none", "scale(0.96)"] }, 200);
  if (!run) {
    node.remove();
    return;
  }
  node.classList.add("gone");
  Object.assign(node.style, { position: "absolute", top: `${top}px`, width: `${width}px`, pointerEvents: "none" });
  run.onfinish = () => node.remove();
}

const inOrder = (accounts) =>
  data.settings.byRank
    ? [...accounts].sort((a, b) => strength(b.solo) - strength(a.solo) || (b.usedAt ?? 0) - (a.usedAt ?? 0) || a.addedAt - b.addedAt)
    : accounts;

function move(id, to) {
  const from = shown.findIndex((account) => account.id === id);
  if (from < 0 || to < 0 || to >= shown.length || from === to) return draw();
  const next = [...shown];
  next.splice(to, 0, ...next.splice(from, 1));
  const all = inOrder(data.accounts).filter((account) => account.id !== id);
  const mine = data.accounts.find((account) => account.id === id);
  if (!mine) return draw();
  const spot = (neighbour) => all.findIndex((account) => account.id === neighbour?.id);
  const below = spot(next[to + 1]);
  all.splice(below >= 0 ? below : spot(next[to - 1]) + 1, 0, mine);
  const ranked = data.settings.byRank;
  data.accounts = all;
  data.settings = { ...data.settings, byRank: false };
  draw();
  invoke("arrange", { ids: all.map((account) => account.id) });
  if (ranked) toast("Your own order is on", false, { label: "Sort by rank", run: () => change({ byRank: true }) });
}

function lift() {
  const nodes = shown.map((account) => cards.get(account.id).row);
  for (const node of nodes) for (const run of node.getAnimations()) run.finish();
  menu.hidden = true;
  Object.assign(drag, {
    on: true,
    nodes,
    from: nodes.indexOf(drag.row),
    tops: nodes.map((node) => node.offsetTop),
    heights: nodes.map((node) => node.offsetHeight),
    scroll: rows.scrollTop,
  });
  drag.to = drag.from;
  drag.row.classList.add("lifted");
  document.body.classList.add("sorting");
  rows.setPointerCapture(drag.pointer);
  const roll = () => {
    if (!drag?.on) return;
    const { top, bottom } = rows.getBoundingClientRect();
    const near = Math.min(0, drag.at - top - 46) + Math.max(0, drag.at - bottom + 46);
    const was = rows.scrollTop;
    if (near) rows.scrollTop += Math.max(-12, Math.min(12, near / 4));
    if (rows.scrollTop !== was) shift();
    requestAnimationFrame(roll);
  };
  requestAnimationFrame(roll);
}

function shift() {
  const { nodes, from, tops, heights } = drag;
  const last = nodes.length - 1;
  const wanted = drag.at - drag.start + rows.scrollTop - drag.scroll;
  const by = Math.max(tops[0] - tops[from], Math.min(tops[last] + heights[last] - heights[from] - tops[from], wanted));
  const top = tops[from] + by;
  const bottom = top + heights[from];
  const middle = (index) => tops[index] + heights[index] / 2;
  drag.to = from;
  for (let i = from + 1; i <= last && bottom > middle(i); i++) drag.to = i;
  for (let i = from - 1; i >= 0 && top < middle(i); i--) drag.to = i;
  nodes.forEach((node, index) => {
    const step = index > from && index <= drag.to ? -heights[from] : index < from && index >= drag.to ? heights[from] : 0;
    node.style.transform = index === from ? `translateY(${by}px)` : step ? `translateY(${step}px)` : "";
  });
}

function settle() {
  if (!document.body.classList.contains("sorting")) return;
  document.body.classList.remove("sorting");
  for (const node of rows.children) {
    node.classList.remove("lifted");
    node.style.transform = "";
  }
}

function drop(keep) {
  const { on, row, from, to } = drag;
  drag = null;
  if (!on) return;
  droppedAt = performance.now();
  if (keep && from !== to) move(row.dataset.id, to);
  else draw();
}

function draw() {
  if (drag?.on) return;
  if (language !== data.settings.language) relabel();
  const { accounts, live } = data;
  const words = search.value.toLowerCase().split(/\s+/).filter(Boolean);
  const textOf = (a) => `${a.name}#${a.tag} ${a.login ?? ""} ${a.region} ${a.note} ${a.solo?.tier ?? ""}`.toLowerCase();
  shown = inOrder(accounts).filter((a) => words.every((word) => textOf(a).includes(word)));
  picked = Math.min(picked, shown.length - 1);
  $("find").hidden = accounts.length < FIND_FROM;
  place();
  $("empty").classList.toggle("on", !accounts.length);
  const banner = $("banner");
  if (live.stranger) say(banner.querySelector("p"), t("{0} is signed in to Riot", `${live.stranger.name}#${live.stranger.tag}`));
  banner.classList.toggle("on", Boolean(live.stranger) && !live.busy);
  drawPresence(data.offline);
  drawSettings();
  drawUpdate();
  $("refresh").classList.toggle("off", !live.league || !accounts.length);
  $("refresh").classList.toggle("turning", live.refreshing);
}

function start(account) {
  if (!data.live.busy) invoke("open_account", { id: account.id });
}

function drawPresence(offline) {
  $("online").setAttribute("aria-checked", String(!offline));
  $("offline").setAttribute("aria-checked", String(offline));
}

function drawUpdate() {
  const { step, text, percent, release } = data.update;
  const loading = step === "loading";
  const news = $("news");
  if (release) say(news.querySelector("p"), loading ? t("Downloading {0}, {1}%", release.version, percent) : t("Version {0} is out", release.version));
  news.querySelector("button").disabled = loading;
  news.querySelector("button").hidden = loading;
  news.classList.toggle("on", Boolean(release));
  const [about, button] = $("version").children;
  say(about.children[0], t("Version {0}", data.version));
  say(about.children[1], step === "failed" ? t(text) : step === "latest" ? t("Up to date") : "");
  about.children[1].className = step === "failed" ? "warn" : "";
  say(button, loading ? t("Downloading {0}%", percent) : step === "checking" ? t("Checking") : release ? t("Update to {0}", release.version) : t("Check for updates"));
  button.disabled = loading || step === "checking";
  button.classList.toggle("ready", Boolean(release) && !loading);
}

async function copy(text, label) {
  try {
    await navigator.clipboard.writeText(text);
    toast(`${label} copied`);
  } catch {
    toast("Windows did not allow copying", true);
  }
}

async function openLogins() {
  const found = new Map((await invoke("logins")).map((key) => [key.id, key.login]));
  keys = inOrder(data.accounts).map((account) => ({ account, login: found.get(account.id) }));
  const bit = (text, label) => el("button", { class: "bit", title: t(`Copy ${label.toLowerCase()}`), onclick: () => copy(text, label) }, el("span", {}, text), icon("copy"));
  $("keys").replaceChildren(
    ...keys.map(({ account, login }) =>
      el(
        "div",
        { class: "key" },
        el("b", {}, account.name || login?.username || "", account.tag && el("i", {}, ` #${account.tag}`)),
        login ? el("div", { class: "pair" }, bit(login.username, "Username"), bit(login.password, "Password")) : el("p", {}, t("No password, signs in through Riot")),
      ),
    ),
  );
  $("keys").scrollTop = 0;
  $("copy-all").disabled = $("export").disabled = !keys.some((key) => key.login);
  openView("logins", t("Usernames and passwords"));
}

function loginsAsText() {
  return keys
    .map(({ account, login }) => {
      const about = [account.name && `${account.name} #${account.tag}`, account.region.toUpperCase(), !login && t("signs in through Riot")].filter(Boolean).join(", ");
      return login ? `# ${about}\r\n${login.username}:${login.password}\r\n` : `# ${about}\r\n`;
    })
    .join("\r\n");
}

async function setOffline(on) {
  if (data.offline === on) return;
  drawPresence(on);
  if (await invoke("set_offline", { on })) {
    if (data.live.league) toast("Applies the next time LoL opens");
    return;
  }
  drawPresence(false);
  toast("Put Deceive.exe in Downloads first", true, { label: "Get Deceive", run: () => invoke("get_deceive") });
}

function buildSettings() {
  for (const button of $("language").querySelectorAll("button")) button.onclick = () => change({ language: button.dataset.name });
  for (const [name, label] of Object.entries(THEMES)) {
    const mini = el("span", { class: "mini", data: { theme: name } });
    const button = el("button", { class: "look", onclick: () => change({ theme: name }) }, mini, t(label));
    button.setAttribute("role", "radio");
    button.dataset.name = name;
    $("themes").append(button);
  }
  const dot = (tag, props, color, ...children) => {
    const node = el(tag, props, ...children);
    node.setAttribute("role", "radio");
    if (color) node.style.setProperty("--dot", color);
    $("accents").append(node);
    return node;
  };
  for (const [name, color] of Object.entries(ACCENTS)) {
    dot("button", { class: "dot", title: t(name), onclick: () => change({ accent: color }) }, color).dataset.color = color;
  }
  const input = el("input", { type: "color", id: "own" });
  input.oninput = () => drawSettings({ ...data.settings, accent: input.value });
  input.onchange = () => change({ accent: input.value });
  dot("label", { class: "dot own", title: t("Custom color") }, "", input);
  wait.oninput = () => drawSettings({ ...data.settings, acceptWait: wait.valueAsNumber });
  wait.onchange = () => change({ acceptWait: wait.valueAsNumber });
  for (const button of switches) {
    const { key } = button.dataset;
    button.onclick = () => change({ [key]: !data.settings[key] });
  }
}

function change(part) {
  data.settings = { ...data.settings, ...part };
  draw();
  invoke("save_settings", { settings: data.settings });
}

function drawSettings(settings = data.settings) {
  const { theme, accent } = settings;
  for (const node of $("language").querySelectorAll("button")) node.setAttribute("aria-checked", String(node.dataset.name === settings.language));
  const root = document.documentElement;
  root.dataset.theme = theme;
  root.dataset.motion = settings.motion ? "on" : "off";
  const base = getComputedStyle(root).getPropertyValue("--base").trim();
  root.style.setProperty("--accent", accent);
  root.style.setProperty("--ink", readable(accent, base));
  root.style.setProperty("--on-accent", contrast(accent, base) > contrast(accent, "#ffffff") ? base : "#ffffff");
  for (const node of $("themes").children) node.setAttribute("aria-checked", String(node.dataset.name === theme));
  const own = !Object.values(ACCENTS).includes(accent);
  for (const node of $("accents").children) node.setAttribute("aria-checked", String(node.dataset.color ? node.dataset.color === accent : own));
  const custom = $("accents").lastElementChild;
  if (own) custom.style.setProperty("--dot", accent);
  else custom.style.removeProperty("--dot");
  $("own").value = accent;
  for (const node of switches) node.setAttribute("aria-checked", String(settings[node.dataset.key]));
  $("accept-more").classList.toggle("on", settings.accept);
  $("accept-more").inert = !settings.accept;
  wait.value = settings.acceptWait;
  wait.style.setProperty("--at", settings.acceptWait / wait.max);
  say(wait.nextElementSibling, settings.acceptWait ? t("After {0} s", settings.acceptWait) : t("Instantly"));
}

function showMenu(account, button) {
  const item = (name, label, run, style = "") =>
    el(
      "button",
      {
        class: style,
        onclick: (event) => {
          event.stopPropagation();
          run(event.currentTarget);
        },
      },
      icon(name),
      el("span", {}, t(label)),
    );
  const close = (run) => () => {
    menu.hidden = true;
    run();
  };
  menu.replaceChildren(
    ...(shown[0]?.id === account.id ? [] : [item("top", "Move to top", close(() => move(account.id, 0)))]),
    item("edit", "Edit", close(() => openForm(account))),
    item("key", canOpen(account) ? "Sign in again" : "Sign in", close(() => invoke("sign_in_again", { id: account.id }))),
    item(
      "trash",
      "Remove",
      (self) => {
        if (self.classList.contains("sure")) {
          menu.hidden = true;
          invoke("remove", { id: account.id });
        } else {
          self.classList.add("sure");
          self.querySelector("span").textContent = t("Remove it?");
        }
      },
      "bad",
    ),
  );
  menu.hidden = false;
  const spot = button.getBoundingClientRect();
  const below = spot.bottom + 4 + menu.offsetHeight < innerHeight - 8;
  menu.classList.toggle("up", !below);
  menu.style.left = `${spot.right - menu.offsetWidth}px`;
  menu.style.top = `${below ? spot.bottom + 4 : spot.top - 4 - menu.offsetHeight}px`;
}

function parseLines(text) {
  const list = [];
  const bad = [];
  text.split(/\r?\n/).forEach((line, index) => {
    if (!line.trim() || line.trim().startsWith("# ")) return;
    const at = line.indexOf(":");
    const username = line.slice(0, Math.max(at, 0)).trim();
    const password = line.slice(at + 1).trim();
    if (username && password) list.push({ username, password });
    else bad.push(index + 1);
  });
  return { list, bad };
}

function checkForm() {
  const kind = form.dataset.form;
  const username = $("username").value.trim();
  const password = $("password").value;
  let list = username && password ? [{ username, password }] : [];
  let ok = list.length > 0;
  if (kind === "many") {
    const lines = parseLines($("lines").value);
    list = lines.list;
    ok = list.length > 0 && !lines.bad.length;
    say(form.querySelector(".hint"), lines.bad.length ? t("Line {0} needs username:password", lines.bad[0]) : "");
    say($("save"), list.length > 1 ? t("Add {0}", list.length) : t("Add"));
  } else if (kind === "edit") {
    ok = username ? Boolean(password || editing.login) : !editing.login && !password;
  }
  $("save").disabled = !ok;
  return list;
}

function setKind(kind) {
  form.dataset.form = kind;
  say($("several"), t(kind === "many" ? "Add one" : "Add several"));
  say($("save"), t(kind === "edit" ? "Save" : "Add"));
  checkForm();
}

function openView(view, heading) {
  document.body.dataset.view = view;
  $("list").inert = view !== "list";
  $("editor").inert = view !== "form";
  $("settings").inert = view !== "settings";
  $("logins").inert = view !== "logins";
  say($("heading"), heading);
}

function openForm(account) {
  editing = account;
  openView("form", account ? account.name || account.login || t("Account") : t("Add account"));
  form.reset();
  hidePassword(true);
  $("username").value = account?.login ?? "";
  $("note").value = account?.note ?? "";
  $("password").placeholder = account?.login ? t("Unchanged") : "";
  setKind(account ? "edit" : "one");
  $(account?.login ? "password" : "username").focus({ preventScroll: true });
  if (account?.login) fillPassword(account.id);
}

async function fillPassword(id) {
  const login = await invoke("reveal", { id });
  if (!login || editing?.id !== id || $("password").value) return;
  hidePassword(false);
  $("password").value = login.password;
  checkForm();
}

function goBack() {
  editing = null;
  if (document.body.dataset.view === "logins") {
    keys = [];
    $("keys").replaceChildren();
    return openView("settings", t("Settings"));
  }
  openView("list", t("Accounts"));
  form.reset();
  document.activeElement?.blur();
}

function hidePassword(hide) {
  $("password").type = hide ? "password" : "text";
  $("peek").title = t(hide ? "Show password" : "Hide password");
  $("peek").replaceChildren(icon(hide ? "eye" : "hidden"));
}

function toast(text, bad = false, action = null) {
  const box = $("toast");
  const [label, button] = box.children;
  label.textContent = t(text);
  button.hidden = !action;
  if (action) {
    button.textContent = t(action.label);
    button.onclick = () => {
      box.classList.remove("on");
      action.run();
    };
  }
  box.classList.toggle("bad", bad);
  box.classList.add("on");
  clearTimeout(toastTimer);
  toastTimer = setTimeout(() => box.classList.remove("on"), bad || action ? 7000 : 3500);
}

form.addEventListener("input", checkForm);
$("lines").addEventListener("keydown", (event) => {
  if (event.key === "Enter" && event.ctrlKey) form.requestSubmit();
});
form.addEventListener("submit", (event) => {
  event.preventDefault();
  const list = checkForm();
  if ($("save").disabled) return;
  const call = editing
    ? ["edit", { id: editing.id, username: $("username").value, password: $("password").value, note: $("note").value }]
    : ["add", { list }];
  goBack();
  invoke(...call);
});

$("several").onclick = () => {
  setKind(form.dataset.form === "many" ? "one" : "many");
  $(form.dataset.form === "many" ? "lines" : "username").focus();
};
$("peek").onclick = () => {
  hidePassword($("password").type === "text");
  $("password").focus();
};
$("new").onclick = () => openForm(null);
$("empty").firstElementChild.onclick = () => openForm(null);
$("by-hand").onclick = () => {
  goBack();
  invoke("add_by_hand");
};
$("news").querySelector("button").onclick = () => invoke("install_update");
$("version").querySelector("button").onclick = () => invoke(data.update.release ? "install_update" : "check_update");
$("show-logins").append(icon("next"));
$("show-logins").onclick = openLogins;
$("copy-all").onclick = () => copy(loginsAsText(), "Everything");
$("export").onclick = async () => {
  try {
    await invoke("export", { text: loginsAsText() });
    toast("Saved to Downloads. Anyone with this file can read the passwords");
  } catch (text) {
    toast(text, true);
  }
};
$("set").onclick = () => openView("settings", t("Settings"));
$("back").onclick = goBack;
$("online").onclick = () => setOffline(false);
$("offline").onclick = () => setOffline(true);
$("minimize").onclick = () => invoke("minimize");
$("close").onclick = () => invoke("close");
$("refresh").onclick = () => invoke("refresh").catch((text) => toast(text, true));
$("banner").querySelector("button").onclick = () => invoke("add_stranger");
search.addEventListener("input", () => {
  picked = search.value.trim() ? 0 : -1;
  draw();
});
addEventListener("mousedown", (event) => {
  if (!menu.hidden && !event.target.closest("#menu")) menu.hidden = true;
});
rows.addEventListener("scroll", () => (menu.hidden = true));
rows.addEventListener("pointerdown", (event) => {
  const row = event.target.closest(".row:not(.gone)");
  if (event.button !== 0 || !row || shown.length < 2 || event.target.closest("button")) return;
  drag = { row, pointer: event.pointerId, start: event.clientY, at: event.clientY, on: false };
});
addEventListener("pointermove", (event) => {
  if (event.pointerId !== drag?.pointer) return;
  if (!(event.buttons & 1)) return drop(false);
  drag.at = event.clientY;
  if (!drag.on && Math.abs(drag.at - drag.start) < 6) return;
  if (!drag.on) lift();
  shift();
});
addEventListener("pointerup", (event) => event.pointerId === drag?.pointer && drop(true));
addEventListener("pointercancel", (event) => event.pointerId === drag?.pointer && drop(false));

dragBar($("bar"));

addEventListener("keydown", (event) => {
  const list = document.body.dataset.view === "list";
  const key = event.key.toLowerCase();
  if (event.ctrlKey && key === "n") {
    event.preventDefault();
    if (list) openForm(null);
  } else if (event.ctrlKey && key === "f") {
    event.preventDefault();
    if (list && !$("find").hidden) search.select();
  } else if (event.key === "Escape") {
    if (drag?.on) drop(false);
    else if (!menu.hidden) menu.hidden = true;
    else if (!list) goBack();
    else if (search.value) {
      search.value = "";
      draw();
    }
  } else if (list && (event.key === "ArrowDown" || event.key === "ArrowUp")) {
    event.preventDefault();
    const step = event.key === "ArrowDown" ? 1 : -1;
    const held = event.altKey && shown[picked];
    picked = Math.max(0, Math.min(shown.length - 1, picked + step));
    if (held && shown[picked] !== held) move(held.id, picked);
    shown.forEach((account, index) => cards.get(account.id).row.classList.toggle("on", index === picked));
    cards.get(shown[picked]?.id)?.row.scrollIntoView({ block: "nearest", behavior: still() ? "auto" : "smooth" });
  } else if (list && event.key === "Enter" && shown[picked] && !event.target.closest("button")) {
    start(shown[picked]);
  }
});

let loading = false;
let again = false;
async function load() {
  if (loading) {
    again = true;
    return;
  }
  loading = true;
  data = await invoke("load");
  draw();
  loading = false;
  if (again) {
    again = false;
    load();
  }
}

await listen("changed", load);
await listen("notice", ({ text, bad }) => toast(text, bad));
await load();
if (!data.installed) toast("Riot Client was not found", true);
await invoke("ready");
