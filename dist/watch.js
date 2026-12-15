"use strict";

// A single search viewport for the native SQLite index and the checkout preview.
const watch = (() => {
  function read(key, fallback) {
    try { return JSON.parse(localStorage.getItem(`v6:${key}`)) ?? fallback; }
    catch { return fallback; }
  }
  function store(key, value) {
    try { localStorage.setItem(`v6:${key}`, JSON.stringify(value)); }
    catch { notice("Storage full · changes kept for this session"); }
  }

  const lists = read("lists", [{name:"Favorites", ids:[]}]);
  const recent = read("recent", []);
  let alerts = read("alerts", []);
  const view = $("viewport"), grid = $("stations");
  const rowHeight = 86, pageSize = 80;
  const time = seconds => new Date(seconds*1000).toLocaleTimeString([], {hour:"2-digit", minute:"2-digit"});
  const now = () => Math.floor(Date.now()/1000);
  const guide = () => tab === "guide";
  const watching = () => tab === "channels" || guide();
  const filters = ["language","country","category","height","score"];
  let generation = 0, debounce, frame, current, total = 0, lastFirst = -1;
  let channels, programs, catalogSha, catalogLocal, guideSha, selected, stationFilter = "";
  let webRows, webShows, previewLibrary, previewResults;
  const pages = new Map();
  const logos = new Map();
  const visibleLogos = new IntersectionObserver(records=>{
    for (const {target:img,isIntersecting} of records) {
      if (!isIntersecting || !img.isConnected) continue;
      visibleLogos.unobserve(img);
      const {id,url} = img.dataset;
      if (!native) { img.src=url; continue; }
      if (!logos.has(url)) {
        while (logos.size >= 48) logos.delete(logos.keys().next().value);
        logos.set(url, native.invoke("logo",{local,id}).catch(()=>null));
      }
      logos.get(url).then(src=>{ if (src && img.isConnected) img.src=src; });
    }
  }, {root:view,rootMargin:"80px"});

  $("preferences").onclick = () => $("prefs").showModal();
  for (const key of ["theme","lite","low"]) {
    const field = $(key);
    const property = key === "theme" ? "value" : "checked";
    field[property] = read(key, key === "theme" ? "dark" : false);
    field.onchange = () => {
      store(key, field[property]);
      document.documentElement.dataset.theme = $("theme").value;
      if (watching()) render();
    };
  }
  document.documentElement.dataset.theme = $("theme").value;

  function choices(field, entries) {
    const value = field.value;
    field.replaceChildren(...entries.map(([text, key]) => new Option(text, key)));
    if (entries.some(([,key]) => String(key) === value)) field.value = value;
  }
  function refreshLists() {
    choices($("list"), [["All channels",""],["Recently watched","recent"],...lists.map((item,i)=>[item.name,i])]);
  }
  function fillDays() {
    const days = [["On now","now"],["Next 7 days","week"]];
    for (let i=0;i<7;i++) {
      const d = new Date();
      d.setDate(d.getDate()+i);
      days.push([i ? d.toLocaleDateString([], {weekday:"short", day:"numeric", month:"short"}) : "Today", String(i)]);
    }
    choices($("day"), days);
  }
  refreshLists();
  fillDays();

  // The preview uses the same checksummed files as the native apps. Keep the
  // previous response until its replacement has passed the integrity check.
  async function bundle(file, meta) {
    const url = webRoot + file;
    const cache = await window.caches?.open("iptv-v6").catch(()=>null);
    async function valid(response) {
      if (!response?.ok) return false;
      const data = await response.clone().arrayBuffer();
      if (data.byteLength !== meta.bytes) return false;
      if (!crypto.subtle) return true;
      const hash = new Uint8Array(await crypto.subtle.digest("SHA-256",data));
      return Array.from(hash,b=>b.toString(16).padStart(2,"0")).join("") === meta.sha256;
    }
    let response = await cache?.match(url);
    if (!await valid(response)) {
      response = await get(url);
      if (!await valid(response)) throw new Error("Catalog changed. Please refresh.");
      await cache?.put(url,response.clone()).catch(()=>{});
    }
    return new Response(response.body.pipeThrough(new DecompressionStream("gzip")));
  }

  async function sync(isGuide) {
    const meta = isGuide ? (library.guide || read("index",null)?.data?.guide) : library.stations;
    if (!meta) throw new Error(isGuide ? "No guide available. Refresh the published library." : "Refresh to get the channel catalog.");
    if (native) {
      const fresh=await native.invoke("sync_catalog",{local,guide:isGuide,sha:meta.sha256,count:isGuide ? meta.programs : meta.count});
      if (!fresh) notice(isGuide ? "Using the last saved guide" : "Using the last saved channel catalog");
      return fresh;
    }
    if (isGuide) {
      const text = await (await bundle("guide.jsonl.gz",meta)).text();
      if (guideSha === meta.sha256) webShows = new Map(text.trimEnd().split("\n").map(line => JSON.parse(line)));
    } else {
      const rows = await (await bundle("channels.json.gz",meta)).json();
      if (catalogSha !== meta.sha256) return;
      for (const r of rows) {
        const first = r.streams[0];
        Object.assign(r,{height:first.height,score:first.score,checks:first.checks,latency:first.latency,mirrors:r.streams.length-1});
        r.tokens = [r.name,r.language,r.country,r.category,r.tvg,...r.streams.map(s=>s.source)].join(" ").toLowerCase();
      }
      webRows = rows;
    }
  }

  function ready(isGuide) {
    if (isGuide) {
      if (!programs) programs=sync(true).catch(e=>{ programs=null; throw e; });
      return programs;
    }
    if (!channels) channels=sync(false).catch(e=>{ channels=null; throw e; });
    return channels;
  }

  function catalog(data) {
    const sha = data.stations?.sha256;
    const guideHash = (data.guide || read("index",null)?.data?.guide)?.sha256;
    if (sha !== catalogSha || catalogLocal !== local) {
      catalogSha = sha;
      catalogLocal = local;
      channels = programs = webRows = webShows = null;
    } else if (native) {
      // A manual refresh retries a previously interrupted background download.
      channels=programs=null;
    }
    if (guideHash !== guideSha) { guideSha=guideHash; programs=webShows=null; }
    for (const [group,key] of [["languages","language"],["countries","country"],["categories","category"]]) {
      const options = Object.keys(data[group]).map(value => {
        const label = key==="country" && region && /^[A-Z]{2}$/.test(value) ? `${region.of(value)} (${value})` : value;
        return [label,value];
      }).sort((a,b)=>a[0].localeCompare(b[0]));
      choices($(key),[[`Any ${key}`,""],...options]);
    }
    if (native && sha && !$("lite").checked) ready(false).catch(()=>{});
  }

  function webSearch(q) {
    const tokens = q.text.trim().toLowerCase().split(/\s+/);
    const order = q.ids && new Map(q.ids.map((id,i)=>[id,i]));
    const results = [];
    for (const row of webRows) {
      if (order && !order.has(row.id) || q.station && q.station!==row.id ||
          q.language && q.language!==row.language || q.category && q.category!==row.category ||
          q.country && q.country!==row.country || q.height>row.height || q.score>row.score) continue;
      const hit = tokens.every(s=>row.tokens.includes(s));
      if (q.stop) {
        for (const [start,stop,title] of webShows.get(row.id) || []) {
          if (start<q.stop && stop>q.start && (hit || tokens.every(s=>title.toLowerCase().includes(s))))
            results.push({...row,start,stop,title});
        }
      } else if (hit) results.push(row);
    }
    if (q.stop) results.sort((a,b)=>a.start-b.start);
    else if (order) results.sort((a,b)=>order.get(a.id)-order.get(b.id));
    else if (q.text) {
      const phrase=q.text.trim().toLowerCase();
      const rank=row=>row.name.toLowerCase()===phrase ? 0 : row.name.toLowerCase().startsWith(phrase) ? 1 : 2;
      results.sort((a,b)=>rank(a)-rank(b));
    }
    return results;
  }
  async function query(q) {
    if (native) return native.invoke("search_catalog", {local,query:q});
    if (!q.offset && !q.station) previewResults = webSearch(q);
    const all = q.station ? webSearch(q) : previewResults;
    return {total:all.length,rows:all.slice(q.offset,q.offset+pageSize)};
  }
  function activeIds() {
    const id=$("list").value;
    return id==="recent" ? recent : id!=="" ? lists[id].ids : undefined;
  }
  function criteria() {
    const q = { text:$("query").value, offset:0 };
    for (const id of filters) q[id] = ["height","score"].includes(id) ? Number($(id).value) : $(id).value;
    if (!guide()) q.ids = activeIds();
    else {
      const day=$("day").value;
      q.start=now();
      if (day==="now") q.stop=q.start+1;
      else if (day==="week") q.stop=q.start+7*86400;
      else {
        const date=new Date();
        date.setHours(0,0,0,0);
        date.setDate(date.getDate()+Number(day));
        q.start=Math.max(q.start,Math.floor(date.getTime()/1000));
        date.setDate(date.getDate()+1);
        q.stop=Math.floor(date.getTime()/1000);
      }
      if (stationFilter) q.station=stationFilter;
    }
    return q;
  }

  function show(id) {
    $("tabs").querySelector(`[data-tab="${id}"]`).click();
  }
  function downloadList(rows) {
    const body = rows.map(row => {
      const s=row.streams[0];
      const headers=Object.entries(s.headers||{}).map(([k,v])=>`#EXTVLCOPT:http-${k.toLowerCase()}=${v}\n`).join("");
      return `#EXTINF:-1,${row.name.replace(/[\r\n]/g," ")}\n${headers}${s.url}\n`;
    }).join("");
    const link=element("a");
    link.href=URL.createObjectURL(new Blob(["#EXTM3U\n",body],{type:"audio/x-mpegurl"}));
    link.download="my-channels.m3u";
    link.click();
    setTimeout(()=>URL.revokeObjectURL(link.href),30000);
  }
  $("export").onclick=async ()=>{
    const ids=activeIds();
    if (!ids?.length) return;
    try {
      if (native) {
        if (await native.invoke("save_custom",{ids,local})) notice("Playlist saved");
      } else downloadList(webSearch({ids,text:""}));
    } catch (e) { fail(e); }
  };
  function remember(row) {
    const i=recent.indexOf(row.id);
    if (i>=0) recent.splice(i,1);
    recent.unshift(row.id);
    recent.splice(60);
    store("recent",recent);
  }
  // Only the browser preview needs a JS demuxer. Native packages use Media3
  // and libmpv and neither ship nor load this optional script.
  function loadHls() {
    if (!previewLibrary) previewLibrary=new Promise((resolve,reject)=>{
      const script=document.createElement("script");
      script.src="https://cdn.jsdelivr.net/npm/hls.js@1.7.5/dist/hls.light.min.js";
      script.integrity="sha384-/BeMujhYypqhHfF/9NoUd/mu4azOqthJxhAorPzxz/v+J/NBslwnsuXAKDjKNGMv";
      script.crossOrigin="anonymous";
      script.onload=()=>resolve(window.Hls);
      script.onerror=()=>{ previewLibrary=null; reject(new Error("Could not load the browser player.")); };
      document.head.append(script);
    });
    return previewLibrary;
  }
  function play(row, mirror=0) {
    $("station").close();
    $("error").hidden=true;
    if (native) {
      const progress = new native.Channel();
      let opened=false;
      progress.onmessage=message=>{
        if (!opened) { remember(row); opened=true; }
        notice(message);
      };
      native.invoke("play",{local,id:row.id,mirror,low:$("low").checked,progress}).catch(fail);
      return;
    }
    const dialog=$("web-player"), video=dialog.querySelector("video");
    const streams=[...row.streams];
    streams.unshift(...streams.splice(mirror,1));
    $("web-title").textContent=row.name;
    $("open-m3u").onclick=()=>downloadList([{...row,streams}]);
    let hls, index=0, closed=false;
    const status=$("playback-state");
    const next=()=>{
      if (closed) return;
      hls?.destroy();
      if (index>=streams.length) {
        status.textContent="Browser playback unavailable. Try the native app or open this M3U in your player.";
        return;
      }
      const stream=streams[index++];
      status.textContent=`Opening stream ${index} of ${streams.length}…`;
      if (video.canPlayType("application/vnd.apple.mpegurl")) {
        video.onerror=next;
        video.src=stream.url;
        video.play().catch(()=>{});
        return;
      }
      loadHls().then(Hls=>{
        if (closed) return;
        if (!Hls?.isSupported()) throw new Error("No HLS support");
        hls=new Hls({maxBufferLength:12,backBufferLength:5,capLevelToPlayerSize:true});
        hls.on(Hls.Events.ERROR,(_,data)=>{ if (data.fatal) next(); });
        hls.on(Hls.Events.MANIFEST_PARSED,()=>{
          if ($("low").checked) hls.currentLevel=0;
          video.play().catch(()=>{ status.textContent="Press Play to start"; });
        });
        hls.loadSource(stream.url);
        hls.attachMedia(video);
      }).catch(()=>{ status.textContent="Use Save M3U to open this channel in your player."; });
    };
    video.onplaying=()=>{ remember(row); status.textContent=`Live · Stream ${index} of ${streams.length}`; };
    dialog.onclose=()=>{
      closed=true;
      hls?.destroy();
      video.onerror=video.onplaying=null;
      video.removeAttribute("src");
      video.load();
    };
    dialog.showModal();
    next();
  }
  function membership(item,id) {
    const idx=item.ids.indexOf(id);
    if (idx===-1) item.ids.push(id); else item.ids.splice(idx,1);
    store("lists",lists);
    if (activeIds()===item.ids && !guide()) render();
    else { lastFirst=-1; draw(); }
  }
  function editor() {
    $("list-editor").replaceChildren();
    for (const [i,item] of lists.entries()) {
      const label=element("label");
      const check=element("input");
      check.type="checkbox";
      check.checked=item.ids.includes(selected.id);
      check.onchange=()=>membership(item,selected.id);
      label.append(check,item.name);
      if (i>0 && !item.ids.length) {
        const remove=element("button","Delete empty list");
        remove.type="button";
        remove.onclick=()=>{ lists.splice(i,1); store("lists",lists); refreshLists(); editor(); render(); };
        label.append(remove);
      }
      $("list-editor").append(label);
    }
  }
  $("new-list").onclick=()=>{
    const name=$("list-name").value.trim();
    if (!name || lists.some(item=>item.name===name)) { $("list-name").focus(); return; }
    lists.push({name,ids:[selected.id]});
    store("lists",lists);
    $("list-name").value="";
    refreshLists();
    editor();
  };

  async function info(row) {
    selected=row;
    $("station-name").textContent=row.name;
    $("station-info").textContent=details(row);
    $("mirrors").replaceChildren();
    $("list-name").value="";
    $("playing-now").textContent="Looking up the TV guide…";
    editor();
    $("station").showModal();
    const start=now();
    ready(true).then(()=>query({start,stop:start+7*86400,station:row.id,text:"",offset:0})).then(result=>{
      if (selected!==row) return;
      const el=$("playing-now");
      el.textContent=result.total ? "" : "No upcoming listings for this channel.";
      for (const item of result.rows.slice(0,2)) {
        el.append(element("p",`${item.start<=start ? "Now" : time(item.start)} · ${item.title}`));
      }
      if (result.total) {
        const btn=element("button","Full schedule");
        btn.type="button";
        btn.onclick=()=>{
          $("station").close();
          resetFilters();
          $("day").value="week";
          stationFilter=row.id;
          show("guide");
        };
        el.append(btn);
      }
    }).catch(()=>{ if (selected===row) $("playing-now").textContent="TV guide unavailable."; });
    const streams=native ? await native.invoke("channel_info",{local,id:row.id}) : row.streams;
    if (selected!==row) return;
    for (const [i,s] of streams.entries()) {
      const line=element("div",null,"actions");
      const label=`${i ? `Backup ${i}` : "Primary"} · ${s.height ? `${s.height}p · `:""}${s.successes}/${s.checks} checks · ${fmt(s.latency)} ms`;
      const start=button("play",label,()=>play(row,i),"secondary");
      const link=button("copy","Copy stream address",()=>copy(s.url));
      start.type=link.type="button";
      line.append(start,link);
      $("mirrors").append(line);
    }
  }

  function reminderKey(r) { return `${r.id}:${r.start}`; }
  function removeReminder(key) {
    alerts=alerts.filter(r=>reminderKey(r)!==key);
    store("alerts",alerts);
  }
  function reminder(row,btn) {
    const key=reminderKey(row);
    if (alerts.some(r=>reminderKey(r)===key)) removeReminder(key);
    else {
      alerts.push({id:row.id,name:row.name,title:row.title,start:row.start,stop:row.stop});
      store("alerts",alerts);
      notice("Reminder set · leave the app open");
    }
    btn.setAttribute("aria-pressed", alerts.some(r=>reminderKey(r)===key));
  }
  function checkAlerts() {
    for (const r of alerts.filter(r=>r.start<=now())) {
      if (r.stop>now()) {
        const box=$("alert-list");
        box.replaceChildren(element("p",`Starting now · ${r.title} on ${r.name}`));
        if (!$("alerts").open) $("alerts").showModal();
      }
      removeReminder(reminderKey(r));
    }
  }
  $("reminders").onclick=()=>{
    const box=$("alert-list");
    box.textContent=alerts.length ? "" : "No reminders set.";
    for (const r of [...alerts].sort((a,b)=>a.start-b.start)) {
      const btn=element("button",`${new Date(r.start*1000).toLocaleString()} · ${r.title} · Cancel`);
      btn.type="button";
      btn.onclick=()=>{ removeReminder(reminderKey(r)); btn.remove(); lastFirst=-1; draw(); };
      box.append(btn);
    }
    $("alerts").showModal();
  };
  checkAlerts();
  setInterval(checkAlerts,15000);

  function details(row) {
    return [row.language,row.country,row.category,row.height && `${row.height}p`,
      row.checks && `${row.score}%`,row.mirrors && `+${row.mirrors} backup${row.mirrors===1?"":"s"}`].filter(Boolean).join(" · ");
  }
  function card(row,index) {
    const item=element("article",null,"row channel");
    item.style.top=`${index*rowHeight}px`;
    item.dataset.index=index;
    const tile=element("div",null,"tile");
    tile.append(icon("tv"));
    if (!$("lite").checked && /^https:\/\//i.test(row.logo)) {
      const img=element("img");
      img.alt="";
      img.loading="lazy";
      img.decoding="async";
      img.referrerPolicy="no-referrer";
      img.onload=()=>{ tile.firstChild.remove(); img.style.opacity="1"; };
      img.style.opacity="0";
      img.dataset.id=row.id;
      img.dataset.url=row.logo;
      visibleLogos.observe(img);
      tile.append(img);
    }
    const text=element("button",null,"details");
    text.append(element("strong",row.title || row.name));
    let subtitle=details(row);
    if (row.title) {
      const when=new Date(row.start*1000);
      const day=when.toDateString()===new Date().toDateString()?"":`${when.toLocaleDateString()} · `;
      subtitle=`${day}${time(row.start)} – ${time(row.stop)} · ${row.name}`;
    }
    text.append(element("small",subtitle));
    text.title=subtitle;
    text.onclick=()=>info(row).catch(fail);
    const controls=element("div",null,"actions");
    if (row.title && row.start>now()) {
      const bell=button("bell",`Remind me about ${row.title}`,()=>reminder(row,bell));
      bell.setAttribute("aria-pressed",alerts.some(r=>reminderKey(r)===reminderKey(row)));
      controls.append(bell);
    } else {
      const star=button("star",`Favorite ${row.name}`,()=>membership(lists[0],row.id));
      star.setAttribute("aria-pressed",lists[0].ids.includes(row.id));
      controls.append(star);
    }
    controls.append(button("dots",`Details for ${row.name}`,()=>info(row)),button("play",`Play ${row.name}`,()=>play(row)));
    item.append(tile,text,controls);
    return item;
  }

  // Recycle only the visible window and its short overscan. Never append an
  // unbounded set of nodes or pass the whole catalog through Tauri IPC.
  function draw() {
    if (!watching() || !total) return;
    const first=Math.max(0,Math.floor(view.scrollTop/rowHeight)-3);
    if (first===lastFirst) return;
    const end=Math.min(total, first+Math.ceil(view.clientHeight/rowHeight)+7);
    const reuse=new Map([...grid.children].map(el=>[Number(el.dataset.index),el]));
    const version=generation;
    if (lastFirst===-1) { visibleLogos.disconnect(); grid.replaceChildren(); reuse.clear(); }
    lastFirst=first;
    for (const [idx,el] of reuse) if (idx<first || idx>=end) {
      const img=el.querySelector("img");
      if (img) visibleLogos.unobserve(img);
      el.remove();
    }
    for (let index=first;index<end;index++) {
      const offset=Math.floor(index/pageSize)*pageSize;
      if (!pages.has(offset)) {
        pages.set(offset,null);
        query({...current,offset}).then(result=>{
          if (version!==generation) return;
          pages.set(offset,result.rows);
          lastFirst=-1;
          draw();
        }).catch(e=>{ if (version===generation) { pages.delete(offset); fail(e); } });
      }
      const row=pages.get(offset)?.[index-offset];
      if (!reuse.has(index) && row) grid.append(card(row,index));
    }
    for (const offset of pages.keys()) {
      if (offset<first-pageSize*2 || offset>end+pageSize) pages.delete(offset);
    }
  }
  view.onscroll=()=>{
    cancelAnimationFrame(frame);
    frame=requestAnimationFrame(draw);
  };
  window.addEventListener("resize",()=>{ lastFirst=-1; grid.replaceChildren(); draw(); });

  async function find(version) {
    try {
      $("matches").textContent=guide() ? "Loading guide…" : "Opening channel index…";
      await ready(false);
      if (guide()) await ready(true);
      if (version!==generation) return;
      current=criteria();
      const result=await query(current);
      if (version!==generation) return;
      if (current.text) {
        const labels=[...new Set(result.rows.slice(0,8).map(row=>row.title||row.name))];
        $("suggestions").replaceChildren(...labels.map(name=>new Option(name,name)));
      }
      pages.clear();
      pages.set(0,result.rows);
      total=result.total;
      grid.style.height=`${total*rowHeight}px`;
      grid.replaceChildren();
      view.scrollTop=0;
      lastFirst=-1;
      $("matches").textContent=`${fmt(total)} ${guide()?"programs":"channels"}` +
        (result.suggestion ? ` · Showing matches for “${result.suggestion}”` : "") +
        (stationFilter ? " · Single channel" : "");
      $("export").hidden=guide() || !activeIds()?.length || !total;
      if (!total) grid.append(element("p","No results. Try another search or reset the filters.","empty"));
      draw();
    } catch (e) {
      if (version===generation) { $("matches").textContent=String(e); grid.replaceChildren(); }
    }
  }
  function render() {
    const active=watching();
    const version=++generation;
    clearTimeout(debounce);
    $("suggestions").replaceChildren();
    $("filters").hidden=$("showing").hidden=view.hidden=!active;
    document.body.classList.toggle("watching",active);
    $("rows").hidden=active;
    total=0;
    visibleLogos.disconnect();
    if ($("lite").checked) logos.clear();
    grid.replaceChildren();
    if (!active) { stationFilter=""; previewResults=null; pages.clear(); return false; }
    if (!guide()) stationFilter="";
    $("options").hidden=$("more").hidden=$("export").hidden=true;
    $("day").hidden=$("reminders").hidden=!guide();
    $("list").hidden=guide();
    if (!library) { $("matches").textContent="Waiting for the library…"; return true; }
    debounce=setTimeout(()=>find(version),$("query").value ? 35 : 0);
    return true;
  }
  function resetFilters() {
    stationFilter="";
    $("query").value="";
    for (const key of [...filters,"list","day"]) $(key).selectedIndex=0;
  }
  $("reset").onclick=()=>{ resetFilters(); render(); };
  $("filters").onchange=render;
  setInterval(()=>{ if (guide() && !document.hidden && !view.scrollTop && !document.querySelector("dialog[open]")) { fillDays(); render(); } },60000);
  document.addEventListener("keydown",e=>{
    if (document.querySelector("dialog[open]") || e.target.matches("input,select")) return;
    if (e.key==="/") { e.preventDefault(); $("query").focus(); return; }
    const row=e.target.closest(".channel");
    if (row && ["ArrowDown","ArrowUp"].includes(e.key)) {
      e.preventDefault();
      const index=Number(row.dataset.index)+(e.key==="ArrowDown"?1:-1);
      grid.querySelector(`[data-index="${index}"] .details`)?.focus();
    } else if (["ArrowLeft","ArrowRight"].includes(e.key)) {
      const group=e.target.closest(".channel,nav");
      if (!group) return;
      const items=[...group.querySelectorAll("button")];
      items[items.indexOf(e.target)+(e.key==="ArrowRight"?1:-1)]?.focus();
    }
  });
  return {catalog,render,store,read};
})();
