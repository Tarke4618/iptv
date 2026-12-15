"use strict";

const $ = id => document.getElementById(id);
const native = window.__TAURI__?.core;
const base = "https://raw.githubusercontent.com/Tarke4618/iptv/main/playlists/";
const fmt = n => n.toLocaleString();
const names = {
  sports_live: "Live Sports", fast_movies_tv: "FAST Movies & Live TV",
  hd_1080p: "HD & 4K", multi_audio: "Multi-Audio Tracks", with_backups: "All Channels + Backups"
};
const groups = { languages: "Language", countries: "Country", categories: "Category", special: "Collection", searches: "Search", sources: "Source" };
const region = typeof Intl.DisplayNames === "function" && new Intl.DisplayNames(["en"], { type: "region" });
let tab = "featured", limit = 40, local = false, busy = false, discovered = null;
let entries = [], library = null, webRoot = base, timer;
let saved = new Set();
try { saved = new Set(JSON.parse(localStorage.getItem("saved") || "[]")); } catch { /* private window */ }

function icon(name) {
  const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
  const use = document.createElementNS(svg.namespaceURI, "use");
  use.setAttribute("href", `#${name}`);
  svg.setAttribute("aria-hidden", "true");
  svg.append(use);
  return svg;
}

function element(tag, text, className) {
  const el = document.createElement(tag);
  if (text) el.textContent = text;
  if (className) el.className = className;
  return el;
}

function notice(message) {
  $("toast").textContent = message;
  $("toast").hidden = false;
  clearTimeout(timer);
  timer = setTimeout(() => { $("toast").hidden = true; }, 2600);
}

function setBusy(message = "") {
  busy = Boolean(message);
  for (const name of ["origin", "refresh", "build", "discover"]) $(name).disabled = busy;
  $("progress").textContent = message;
  $("progress").hidden = !message;
  if (busy) $("error").hidden = true;
}

function fail(error) {
  $("error").textContent = String(error);
  $("error").hidden = false;
}

async function copy(url) {
  try {
    await navigator.clipboard.writeText(url);
    notice("URL copied");
  } catch {
    const input = $("manual").querySelector("input");
    input.value = url;
    $("manual").showModal();
    input.select();
  }
}

async function get(url) {
  const res = await fetch(url, { cache: "no-cache", signal: AbortSignal.timeout(40000) });
  if (!res.ok) throw new Error(`Download failed (${res.status})`);
  return res;
}

async function download(item) {
  if (native) {
    if (await native.invoke("save_playlist", { path: item.path, local })) notice("Playlist saved");
    return;
  }
  const blob = await (await get(webRoot + item.path)).blob();
  if (!(await blob.slice(0, 7).text()).startsWith("#EXTM3U")) throw new Error("Invalid M3U file");
  const link = element("a");
  link.href = URL.createObjectURL(blob);
  link.download = item.path.split("/").pop();
  link.click();
  setTimeout(() => URL.revokeObjectURL(link.href), 30000);
}

function button(symbol, label, handler, style = "square") {
  const btn = element("button", null, style);
  btn.title = label;
  btn.setAttribute("aria-label", label);
  btn.append(icon(symbol));
  if (style !== "square") btn.append(label);
  btn.onclick = async () => {
    btn.disabled = true;
    try { await handler(); } catch (e) { fail(e); }
    finally { btn.disabled = false; }
  };
  return btn;
}

function actions(item, hero = false) {
  const controls = element("div", null, "actions");
  const source = item.group === "sources";
  if (!local || source) {
    controls.append(button(hero ? "link" : "copy", hero ? "Copy URL" : `Copy URL for ${item.name}`,
      () => copy(item.url), hero ? "primary" : "square"));
  }
  if (!source && item.count !== 0) {
    controls.append(button("download", hero ? "Download" : `Download ${item.name}`,
      () => download(item), hero ? (local ? "primary" : "secondary") : "square"));
  }
  if (!hero) {
    const toggle = button("star", `Save ${item.name}`, () => {
      if (saved.has(item.key)) saved.delete(item.key); else saved.add(item.key);
      try { localStorage.setItem("saved", JSON.stringify([...saved])); } catch { notice("Saved for this session only"); }
      toggle.setAttribute("aria-pressed", saved.has(item.key));
      if (tab === "saved") render();
    });
    toggle.setAttribute("aria-pressed", saved.has(item.key));
    controls.append(toggle);
  }
  return controls;
}

function row(original, searching) {
  const item = { ...original };
  if (tab === "languages" && $("backups").querySelector("input").checked && item.backups_url) {
    item.url = item.backups_url;
    item.path = item.url.slice(base.length);
    item.count = item.backups_count;
  }
  let symbol = { languages: "language", countries: "globe", sources: "source" }[item.group] || "layers";
  if (item.group === "categories" || item.group === "special") {
    symbol = Object.entries({ sports: /sports/i, movies: /movie|cinema|film/i, news: /news/i, music: /music/i, audio: /audio/i })
      .find(([, re]) => re.test(item.name))?.[0] || (item.group === "special" ? "tv" : "layers");
  }
  const tile = element("div", null, `tile ${symbol}`);
  tile.append(icon(symbol === "language" ? "lang-icon" : symbol));
  const info = element("div", null, "details");
  let desc = item.count == null ? "M3U playlist" : `${fmt(item.count)} stream${item.count === 1 ? "" : "s"}`;
  if (item.group === "sources") {
    desc = item.imported == null ? new URL(item.url).hostname :
      `${fmt(item.alive)} verified · ${fmt(item.imported)} imported · ${fmt(item.exclusive_verified || 0)} exclusive`;
  } else if (searching || tab === "saved") {
    desc = `${groups[item.group]} · ${desc}`;
  }
  info.append(element("strong", item.name), element("small", desc));
  const card = element("article", null, "row");
  card.append(tile, info, actions(item));
  return card;
}

function render() {
  if (watch.render()) return;
  const q = $("query").value.trim().toLowerCase();
  let results;
  if (q && tab === "featured") {
    results = entries;
  } else if (tab === "featured") {
    results = ["special/sports_live", "categories/News", "special/fast_movies_tv", "categories/Music",
      "special/hd_1080p", "special/multi_audio", "categories/Movies", "special/with_backups"]
      .map(key => entries.find(item => item.id.toLowerCase() === key.toLowerCase())).filter(Boolean);
  } else if (tab === "saved") {
    results = entries.filter(item => saved.has(item.key));
  } else if (tab === "sources" && discovered) {
    results = discovered;
  } else {
    results = entries.filter(item => item.group === tab);
  }
  if (q) results = results.filter(item => `${item.name} ${item.id} ${item.url}`.toLowerCase().includes(q));
  $("options").hidden = !q && tab === "featured";
  $("results").textContent = `${fmt(results.length)} ${results.length === 1 ? "result" : "results"}`;
  $("backups").hidden = tab !== "languages";
  $("discover").hidden = tab !== "sources" || !native;
  $("discover").textContent = discovered ? "Show ranked sources" : "Discover sources";
  $("rows").replaceChildren(...results.slice(0, limit).map(item => row(item, Boolean(q))));
  $("more").hidden = results.length <= limit;
  if (!results.length) {
    const msg = q ? "No matching playlists or sources." : tab === "saved" ? "Use the star on a playlist or source to save it here." : "No entries available.";
    $("rows").append(element("p", msg, "empty"));
  }
}

function display(data, onDevice) {
  if (!data?.special?.all || !data.total_channels) throw new Error("No playlists in this library.");
  const list = [];
  for (const group of Object.keys(groups)) {
    const items = Object.entries(data[group] || {}).map(([key, record]) => {
      let name = record.title || names[key] || key;
      if (group === "countries" && region && /^[A-Z]{2}$/.test(key)) name = `${region.of(key)} (${key})`;
      return { ...record, name, id: `${group}/${key}`, group, key: record.url, path: record.path || record.url.slice(base.length) };
    });
    const byName = (a, b) => a.name.localeCompare(b.name);
    items.sort(group === "sources" ? (a, b) =>
      b.exclusive_verified - a.exclusive_verified || b.verified_percent - a.verified_percent || b.alive - a.alive || byName(a,b) : byName);
    list.push(...items);
  }
  entries = list;
  library = data;
  local = onDevice;
  discovered = null;
  $("origin").value = local ? "local" : "public";
  $("status").textContent = `${local ? "On device" : "Published"} · ${data.verified === false ? "Unverified" : "Verified"} M3U`;
  $("summary").textContent = `${fmt(data.total_channels)}\u00a0streams  ·  ${Object.keys(data.languages).length}\u00a0languages  ·  ${Object.keys(data.countries).length}\u00a0regions`;
  $("hero-actions").replaceChildren(...actions(entries.find(item => item.id === "special/all"), true).children);
  if (data.stations) {
    $("hero-actions").prepend(button("play","Watch live", () => $("tabs").querySelector('[data-tab="channels"]').click(),"primary"));
    $("hero-actions").querySelector('[title="Copy URL"]')?.classList.replace("primary","secondary");
  }
  $("updated").textContent = data.generated_at ? `Updated ${new Date(data.generated_at).toLocaleString()}` : "Scheduled every 12 hours";
  $("version").textContent = `IPTV Aggregator ${data.version}`;
  watch.catalog(data);
  render();
}

async function load(onDevice = false, background = false) {
  if (busy) return;
  if (!background) setBusy("Loading playlists…");
  try {
    let data;
    if (native) {
      data = await native.invoke("load_index", { local: onDevice });
    } else {
      // A checkout can serve the included catalog directly, including offline.
      try {
        webRoot = new URL("../playlists/", location.href).href;
        data = await (await get(webRoot + "index.json")).json();
      } catch {
        webRoot = base;
        data = await (await get(base + "index.json")).json();
      }
    }
    if (background && (local || busy)) return;
    if (!data?.special?.all || !data.total_channels) throw new Error("Empty catalog");
    if (!onDevice) watch.store("index", { data, webRoot });
    if (background && library?.generated_at === data.generated_at) {
      $("status").textContent = "Published · Verified M3U";
    } else display(data, onDevice);
  } catch (e) {
    if (background) return;
    $("origin").value = local ? "local" : "public";
    if (!library) $("status").textContent = "Library unavailable";
    fail(onDevice ? "No local library available. Choose Build playlist to create one." : `Could not load the library. Try Refresh. ${e}`);
  } finally { if (!background) setBusy(); }
}

$("refresh").onclick = () => load(local);
$("origin").onchange = () => load($("origin").value === "local");
$("query").oninput = () => { limit = 40; render(); };
$("backups").onchange = render;
$("more").onclick = () => { limit += 60; render(); };
$("tabs").onclick = e => {
  const next = e.target.closest("[data-tab]");
  if (!next) return;
  tab = next.dataset.tab;
  for (const btn of $("tabs").children) btn.setAttribute("aria-pressed", btn === next);
  $("query").value = "";
  $("query").placeholder = ({featured:"Search playlists and sources", channels:"Channel, language or source", guide:"Search programs and channels"})[tab] || `Search ${tab}`;
  $("query").setAttribute("aria-label",$("query").placeholder);
  limit = 40;
  render();
};
if (native) {
  $("origin").hidden = $("build").hidden = false;
  $("build").onclick = async () => {
    setBusy("Starting local build…");
    try {
      const progress = new native.Channel();
      progress.onmessage = message => setBusy(message);
      display(await native.invoke("build_playlist_cmd", { progress }), true);
      notice("On-device library updated");
    } catch (e) { fail(`Build failed: ${e}`); }
    finally { setBusy(); }
  };
  $("discover").onclick = async () => {
    if (discovered) { discovered = null; render(); return; }
    setBusy("Checking feed directories…");
    try {
      const feeds = await native.invoke("refresh_sources");
      discovered = feeds.map(feed => ({ ...feed, group: "sources", key: feed.url, id: `sources/${feed.name}` }));
      render();
    } catch (e) { fail(`Discovery failed: ${e}`); }
    finally { setBusy(); }
  };
}
window.addEventListener("DOMContentLoaded", () => {
  const cache = watch.read("index", null);
  if (cache?.data?.special?.all) {
    webRoot = cache.webRoot;
    display(cache.data,false);
    $("status").textContent = "Cached · Published library";
  }
  load(false, Boolean(library));
  setInterval(() => { if (!local && !document.hidden) load(false,true); }, 30*60*1000);
});
