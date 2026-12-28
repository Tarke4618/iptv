"use strict";

const $ = id => document.getElementById(id);
const native = window.__TAURI__?.core;
const base = "https://raw.githubusercontent.com/Tarke4618/iptv/main/playlists/";
const fmt = n => n.toLocaleString();
const names = {
  sports_live: "Live Sports", fast_movies_tv: "FAST Movies & Live TV",
  hd_1080p: "HD & 4K", multi_audio: "Alternate tracks · May repeat a language", with_backups: "All Channels + Backups"
};
const groups = { languages: "Language", countries: "Country", categories: "Category", special: "Collection", searches: "Search", sources: "Source" };
const region = typeof Intl.DisplayNames === "function" && new Intl.DisplayNames(["en"], { type: "region" });
let tab = "home", limit = 40, local = false, busy = false, discovered = null;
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
  for (const name of ["origin", "refresh", "refresh-now", "build", "discover"]) $(name).disabled = busy;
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
    if (btn.hasAttribute("aria-busy")) return;
    btn.setAttribute("aria-busy","true");
    try { await handler(); } catch (e) { fail(e); }
    finally { btn.removeAttribute("aria-busy"); }
  };
  return btn;
}

function actions(item, hero = false) {
  const controls = element("div", null, "actions");
  const source = item.group === "sources";
  if (!local || source) {
    controls.append(button(hero ? "link" : "copy", hero ? "Copy URL" : `Copy URL for ${item.name}`,
      () => copy(!native && item.path && !source ? webRoot+item.path : item.url), hero ? "primary" : "square"));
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
      !library.verified ? `${fmt(item.imported)} imported · Unverified` :
      `${fmt(item.alive)} verified · ${fmt(item.imported)} imported · ${fmt(item.exclusive_verified || 0)} exclusive`;
  } else if (searching || tab === "saved") {
    desc = `${groups[item.group]} · ${desc}`;
  }
  info.append(element("strong", item.name), element("small", desc));
  const history=item.group==="sources" && library.verified && library.source_history?.[item.source];
  if (history?.length) {
    const values=[[item.alive,item.imported],...history].reverse();
    const trend=values.map(([alive,n])=>n ? `${Math.floor(100*alive/n)}%` : "—");
    const line=element("small",`Yield  ${trend.join(" → ")}`,"trend");
    line.title="Verified / imported for the last builds, oldest first. A dash means zero imports.";
    info.append(line);
  }
  const card = element("article", null, "row");
  card.append(tile, info, actions(item));
  return card;
}

function render() {
  const home = tab === "home";
  const section = ["channels","guide","favorites"].includes(tab) ? tab : home ? "home" : "featured";
  $("home").hidden = !home;
  $("catalog").hidden = home;
  $("collection").hidden = $("tabs").hidden = section !== "featured";
  $("diagnostics").hidden = tab !== "sources";
  $("search-help").hidden = section === "featured";
  const shortcut=tab==="channels" && $("list").value;
  const active=[...document.querySelectorAll("[data-list]")].find(btn=>btn.dataset.list===shortcut);
  $("library").textContent = active?.textContent || ({channels:"Live TV",guide:"TV Guide",favorites:"Favorites"})[tab] || "Playlists";
  for (const btn of $("primary").children) btn.setAttribute("aria-pressed",btn.dataset.tab===section);
  for (const btn of document.querySelectorAll("[data-list]")) {
    btn.setAttribute("aria-pressed",btn===active);
    btn.hidden=btn.dataset.list!=="recent" && !watch.collectionIds(btn.dataset.list).length;
  }
  $("sidebar").classList.toggle("in-collection",!!active);
  for (const btn of $("tabs").children) btn.setAttribute("aria-pressed",btn.dataset.tab===tab);
  if (watch.render()) return;
  if (home) { if (library) homePage.render(); return; }
  if (tab === "sources" && library) dashboard(library);
  const q = $("query").value.trim().toLowerCase();
  let results;
  if (q && tab === "featured") {
    results = entries;
  } else if (tab === "featured") {
    const tested=key=>`special/${key}_${native && library?.special[`${key}_native`]?.count ? "native" : "tested"}`;
    results = ["special/telugu_tested", tested("multilingual"), "special/editions_tested", tested("documentaries"),
      "special/telugu_multi_audio", "special/telugu_hub_backups", "special/sports_live", "categories/News", "special/fast_movies_tv", "categories/Music",
      "special/hd_1080p", "special/multi_audio", "categories/Movies", "special/with_backups"]
      .map(key => entries.find(item => item.id.toLowerCase() === key.toLowerCase())).filter(item=>item?.count);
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

let pendingCoverage;
function dashboard(data) {
  const m=data.metrics || {}, s=data.stations || {};
  if (data.verified && data.stations && s.with_backups==null && pendingCoverage!==s) {
    pendingCoverage=s;
    watch.coverage().then(stats=>{
      if (library!==data) return;
      Object.assign(s,stats);
      if (tab==="sources") dashboard(data);
    }).catch(()=>{ if (pendingCoverage===s) pendingCoverage=null; });
  }
  const counters=[
    ["Productive feeds",Object.values(data.sources).filter(row=>row.alive>0).length],
    ["URLs checked",m.checked],["Verified URLs",m.live],["New to rotation",m.discovered_urls],
    ["Recovered",m.recovered_urls],["Renditions rescued",m.repaired],
    ["With backups",s.with_backups],["Multiple hosts",s.multiple_hosts],
    ["Single stream",s.with_backups!=null ? s.count-s.with_backups : null],
    ["Access denied",m.restricted],["Throttled",m.throttled],["Not found",m.missing],
    ["Backup targets",m.backup_candidates],["No imports",Object.values(data.sources).filter(row=>!row.imported).length],
    ["No verified URLs",Object.values(data.sources).filter(row=>row.imported && !row.alive).length]
  ];
  const items=counters.filter(([,v])=>v!=null && data.verified).map(([label,value])=>{
    const item=element("div");
    item.append(element("small",label), element("strong",fmt(value)));
    return item;
  });
  $("diagnostics").replaceChildren(...items);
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
  for (const [label,code] of Object.entries(data.country_aliases||{})) {
    const old=`${base}countries/${label.replace(/[^a-zA-Z0-9_-]+/g,"_").toLowerCase()}.m3u`;
    if (data.countries[code] && saved.delete(old)) saved.add(data.countries[code].url);
  }
  library = data;
  local = onDevice;
  discovered = null;
  $("origin").value = local ? "local" : "public";
  $("status").textContent = `${local ? "On device" : "Published"} · ${data.verified === false ? "Unverified" : "Verified"} M3U`;
  watch.catalog(data);
  $("summary").textContent = `${fmt(data.total_channels)}\u00a0streams  ·  ${Object.keys(data.languages).length}\u00a0languages  ·  ${$("country").options.length-1}\u00a0regions`;
  $("hero-actions").replaceChildren(...actions(entries.find(item => item.id === "special/all"), true).children);
  if (data.stations) {
    $("hero-actions").prepend(button("play","Watch live", () => navigate("channels"),"primary"));
    $("hero-actions").querySelector('[title="Copy URL"]')?.classList.replace("primary","secondary");
  }
  $("updated").textContent = data.generated_at ? `Updated ${new Date(data.generated_at).toLocaleString()}` : "Scheduled every 12 hours";
  $("last-sync").textContent = $("updated").textContent;
  $("version").textContent = `Playlist library ${data.version}`;
  if (openCollection) showCollection();
  else render();
}

const linkedCollection=()=>["#telugu","#multilingual","#editions","#documentaries"].includes(location.hash) ? location.hash.slice(1) : "";
let openCollection=linkedCollection();
function showCollection() {
  const list=openCollection;
  openCollection="";
  if (watch.collectionIds(list).length) navigate("channels",{filters:{list}});
  else if (list==="telugu") navigate("channels",{filters:{language:"Telugu"}});
  else {navigate("channels");notice("This collection is unavailable in the current library.");}
}
window.addEventListener("hashchange",()=>{
  openCollection=linkedCollection();
  if (openCollection && library) showCollection();
});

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
    if (background && library?.generated_at === data.generated_at && library.stations?.sha256===data.stations?.sha256 &&
        ["multilingual_tested","multilingual_native","editions_tested","telugu_tested","documentaries_tested","documentaries_native"]
          .every(key=>library.special[key]?.checked_at===data.special[key]?.checked_at)) {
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
$("query").oninput = () => {
  const text=$("query").value;
  if (["home","channels"].includes(tab) && /^(event|program):/i.test(text)) navigate("guide",{text,filters:{day:"week"}});
  else if (tab==="home" && text) navigate("channels",{text});
  else {limit = 40; render();}
};
$("backups").onchange = render;
$("more").onclick = () => { limit += 60; render(); };
function navigate(next, options={}) {
  playback.stopPreview();
  tab = next;
  watch.resetFilters();
  if (next==="favorites") $("list").value="0";
  for (const [name,value] of Object.entries(options.filters||{})) $(name).value=value;
  $("query").value = options.text || "";
  searchLabel();
  limit = 40;
  window.scrollTo(0,0);
  render();
}
function searchLabel() {
  const label=({home:"Search channels and shows", featured:"Search playlists and sources", channels:"Search channels and shows", guide:"Search programs and channels"})[tab] || `Search ${tab}`;
  $("query").placeholder=matchMedia("(max-width: 610px)").matches ? "Search" : label;
  $("query").setAttribute("aria-label",label);
}
window.addEventListener("resize",searchLabel);
searchLabel();
document.querySelector("header").addEventListener("click",onNavigate);
$("tabs").addEventListener("click",onNavigate);
function onNavigate(e) {
  const shortcut=e.target.closest("[data-list]");
  if (shortcut) return navigate("channels",{filters:{list:shortcut.dataset.list}});
  const next=e.target.closest("[data-tab]");
  if (next) navigate(next.dataset.tab);
}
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
  if (!openCollection) {
    tab=$("start-page").value || "home";
    if (tab==="favorites") $("list").value="0";
    searchLabel();
  }
  const cache = watch.read("index", null);
  if (cache?.data?.special?.all && (!openCollection || cache.data.special[`${openCollection}_tested`])) {
    webRoot = cache.webRoot;
    display(cache.data,false);
    $("status").textContent = "Cached · Published library";
  }
  load(false, Boolean(library));
  let refreshTimer;
  const schedule=()=>{
    clearInterval(refreshTimer);
    const minutes=Number($("catalog-refresh").value);
    if (minutes) refreshTimer=setInterval(() => {
      if (!local && !document.hidden) load(false,true);
    },minutes*60000);
  };
  $("catalog-refresh").addEventListener("change",schedule);
  schedule();
});
