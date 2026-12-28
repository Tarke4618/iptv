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
  let rowHeight = 86;
  const pageSize = 80;
  const time = seconds => new Date(seconds*1000).toLocaleTimeString([], {hour:"2-digit", minute:"2-digit"});
  const now = () => Math.floor(Date.now()/1000);
  const guide = () => tab === "guide";
  const watching = () => tab === "channels" || tab==="favorites" || guide();
  const filters = ["language","country","category","height","score","mirrormin"];
  let generation = 0, debounce, frame, current, total = 0, lastFirst = -1, resumeFocus;
  let channels, programs, catalogSha, catalogLocal, guideSha, selected, stationFilter = "";
  let webRows, webShows, previewResults, guideReady=false;
  // The playback test records indices in one specific version of the bundle.
  // Don't apply them to an older offline database or a different library.
  let tested, collections={};
  const testedIds=()=>Object.keys(tested?.routes||{});
  const testedRoutes=id=>[...new Set(Object.values(collections).flatMap(entry=>entry.routes[id]||[]))];
  const collectionIds=key=>Object.keys(collections[key]?.routes||{});
  const checkedLanguages=id=>collections.multilingual?.languages[id] || collections.editions?.languages[id] ||
    collections.documentaries?.languages[id] || [];
  const checkedAt=(id,index)=>Object.values(collections).find(entry=>entry.routes[id]?.includes(index))?.checked_at;
  function displayNames(rows) {
    return rows.map(row=>{
      const name=tested?.titles?.[row.id] || collections.documentaries?.titles?.[row.id] ||
        collections.editions?.titles?.[row.id] || collections.multilingual?.titles?.[row.id];
      return name ? {...row,name} : row;
    });
  }
  function languageLabel(row) {
    const labels=checkedLanguages(row.id);
    if (labels.length) {
      const first=labels.includes("Telugu") ? "Telugu" : $("preferred").value;
      const visible=labels.includes(first) ? [first,...labels.filter(t=>t!==first)] : labels;
      const suffix=labels.length>3 ? ` +${labels.length-3}` : "";
      return visible.slice(0,3).join(" / ")+suffix;
    }
    return row.telugu_audio && row.language!=="Telugu" ? `${row.language} · Telugu audio` : row.language;
  }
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

  $("preview-setting").hidden=!playback.canPreview;
  const systemTheme=matchMedia("(prefers-color-scheme:light)");
  function appearance() {
    const theme=$("theme").value==="system" ? (systemTheme.matches?"light":"dark") : $("theme").value;
    document.documentElement.dataset.theme=theme;
    document.querySelector('meta[name="theme-color"]').content=theme==="light"?"#f6f7f8":theme==="amoled"?"#000000":"#0e1014";
    document.body.classList.toggle("compact",$("compact").checked);
    document.body.classList.toggle("tv-mode",$("tv-mode").checked);
    document.body.classList.toggle("lite",$("lite").checked);
    document.body.classList.toggle("still",$("reduce-motion").checked);
    $("previews").disabled=$("low").checked || $("lite").checked;
    rowHeight=$("tv-mode").checked?98:$("compact").checked?68:86;
    grid.style.setProperty("--row-height",`${rowHeight}px`);
  }
  systemTheme.addEventListener("change",appearance);
  const defaults={theme:"dark",preferred:"",picture:"","start-page":"home","catalog-refresh":"30",
    "keep-history":true,"auto-update":true,"tv-mode":/Android TV|SmartTV|AFT\w+/.test(navigator.userAgent)};
  for (const key of ["theme","lite","low","compact","tv-mode","previews","preferred","picture","reduce-motion",
                     "start-page","keep-history","catalog-refresh","auto-update"]) {
    const field = $(key);
    const property = field.tagName==="SELECT" ? "value" : "checked";
    const storageKey=key==="picture"?"starting-picture":key;
    field[property] = read(storageKey,defaults[key]??false);
    if (property==="value" && field.selectedIndex===-1) field.selectedIndex=0;
    field.onchange = () => {
      store(storageKey, field[property]);
      appearance();
      if (["lite","compact","tv-mode","preferred"].includes(key) && library) render();
    };
  }
  appearance();

  function choices(field, entries) {
    const value = field.value;
    field.replaceChildren(...entries.map(([text, key]) => new Option(text, key)));
    if (entries.some(([,key]) => String(key) === value)) field.value = value;
  }
  function refreshLists() {
    choices($("list"), [["All channels",""],...Object.entries(collections).map(([key,entry])=>[entry.title,key]),
      ["Recently watched","recent"],...lists.map((item,i)=>[item.name,i])]);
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

  function migrate(map) {
    if (!Object.keys(map).length) return;
    const remap=id=>map[id]||id;
    for (const item of lists) item.ids=[...new Set(item.ids.map(remap))];
    recent.splice(0,recent.length,...new Set(recent.map(remap)));
    for (const alert of alerts) alert.id=remap(alert.id);
    store("lists",lists);store("recent",recent);store("alerts",alerts);
  }
  async function sync(isGuide) {
    const meta = isGuide ? (library.guide || read("index",null)?.data?.guide) : library.stations;
    if (!meta) throw new Error(isGuide ? "No guide available. Refresh the published library." : "Refresh to get the channel catalog.");
    if (native) {
      const fresh=await native.invoke("sync_catalog",{local,guide:isGuide,sha:meta.sha256,count:isGuide ? meta.programs : meta.count});
      if (!isGuide && catalogSha===meta.sha256) {
        if (!fresh && Object.keys(collections).length) {
          if ($("list").value==="telugu") $("language").value="Telugu";
          tested=null;
          collections={};
          refreshLists();
        }
        const ids=[...new Set([...lists.flatMap(l=>l.ids),...recent,...alerts.map(r=>r.id)])];
        if (ids.length) migrate(await native.invoke("resolve_ids",{local,ids}));
      }
      if (!fresh) notice(isGuide ? "Using the last saved guide" : "Using the last saved channel catalog");
      return fresh;
    }
    if (isGuide) {
      const text = await (await bundle("guide.jsonl.gz",meta)).text();
      if (guideSha === meta.sha256) webShows = new Map(text.trimEnd().split("\n").map(line => JSON.parse(line)));
    } else {
      const rows = await (await bundle("channels.json.gz",meta)).json();
      if (catalogSha !== meta.sha256) return;
      const redirects=Object.create(null);
      for (const r of rows) {
        const first = r.streams[0];
        for (const old of r.previous||[]) redirects[old]=r.id;
        const genre=r.category;
        r.country=searchTools.country(r.country);
        r.category=searchTools.category(r.name,genre);
        r.telugu_audio=r.streams.some(s=>s.audio?.some(t=>searchTools.language(t)==="Telugu"));
        for (const s of r.streams) if (s.headers?.["User-Agent"])
          s.headers["User-Agent"]=s.headers["User-Agent"].replace(/^#EXTVLCOPT:http-user-agent=/i,"");
        Object.assign(r,{height:first.height,score:first.score,checks:first.checks,latency:first.latency,mirrors:r.streams.length-1});
        r.tokens = searchTools.fold([r.name,...(r.aliases||[]),r.language,r.country,r.category,genre,r.tvg,...r.streams.map(s=>s.source)].join(" "));
      }
      migrate(redirects);
      webRows = rows;
    }
  }

  function ready(isGuide) {
    if (isGuide) {
      if (!programs) {
        const pending=sync(true).then(fresh=>{
          if (pending===programs) guideReady=true;
          return fresh;
        }).catch(e=>{ if (pending===programs) programs=null; throw e; });
        programs=pending;
      }
      return programs;
    }
    if (!channels) {
      const pending=sync(false).catch(e=>{ if (pending===channels) channels=null; throw e; });
      channels=pending;
    }
    return channels;
  }

  function catalog(data) {
    searchTools.configure(data);
    tested=data.special.telugu_tested;
    collections={};
    for (const key of ["telugu","multilingual","editions","documentaries"]) {
      const installed=native && data.special[`${key}_native`];
      const entry=installed?.count ? installed : data.special[`${key}_tested`];
      if (entry?.count && entry.routes) collections[key]=entry;
    }
    refreshLists();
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
    if (!programs) guideReady=false;
    for (const [group,key] of [["languages","language"],["countries","country"],["categories","category"]]) {
      const values=new Set(Object.keys(data[group]).map(value=>key==="country" ? searchTools.country(value) : key==="category" ? searchTools.category("",value) : value));
      if (key==="category") for (const value of Object.keys(searchTools.genres)) values.add(value);
      if (key==="language") {
        if (tested || data.special.telugu_hub?.count) values.add("Telugu");
        for (const lang of Object.keys(data.audio_codes||{})) values.add(lang);
      }
      const options = [...values].map(value => {
        const label = key==="country" && region && /^[A-Z]{2}$/.test(value) ? `${region.of(value)} (${value})` : value;
        return [label,value];
      }).sort((a,b)=>a[0].localeCompare(b[0]));
      choices($(key),[[`Any ${key}`,""],...options]);
      if (key==="language") {
        choices($("preferred"),[["All languages",""],...options]);
        $("preferred").value=read("preferred","");
        if (!$("preferred").value) $("preferred").selectedIndex=0;
      }
    }
    if (native && sha && !$("lite").checked) ready(false).catch(()=>{});
  }

  function webSearch(q) {
    const tokens = searchTools.fold(q.text||"").trim().split(/\s+/);
    const order = q.ids && new Map(q.ids.map((id,i)=>[id,i]));
    const names=q.names && new Set(q.names.map(s=>s.toLowerCase()));
    const results = [];
    for (const row of webRows) {
      if (order && !order.has(row.id) || q.station && q.station!==row.id ||
          names && !names.has(row.name.toLowerCase()) || q.mirrors>row.mirrors ||
          q.language && q.language!==row.language && !row.streams.some(s=>s.audio?.includes(q.language)) ||
          q.category && q.category!==row.category && !row.category.split(/[,;]\s*/).includes(q.category) ||
          q.audio && !row.streams.some(s=>s.audio?.some(t=>searchTools.language(t).toLowerCase()===q.audio.toLowerCase())) ||
          q.country && q.country!==row.country || q.height>row.height || q.score>row.score) continue;
      const hit = tokens.every(s=>row.tokens.includes(s));
      if (q.stop) {
        for (const [start,stop,title] of webShows.get(row.id) || []) {
          if (start<q.stop && stop>q.start && ((hit && !q.titles_only) || tokens.every(s=>searchTools.fold(title).includes(s))))
            results.push({...row,start,stop,title});
        }
      } else if (q.live_at) {
        const show=webShows?.get(row.id)?.find(([start,stop])=>start<=q.live_at && stop>q.live_at);
        if (show && (hit || tokens.every(s=>searchTools.fold(show[2]).includes(s)))) results.push({...row,on_now:show[2]});
        else if (hit) results.push(row);
      } else if (hit) results.push(row);
    }
    if (q.stop) results.sort((a,b)=>a.start-b.start);
    else if (order) results.sort((a,b)=>order.get(a.id)-order.get(b.id));
    else if (q.ranked) results.sort((a,b)=>b.score-a.score || b.checks-a.checks || b.mirrors-a.mirrors || b.height-a.height);
    else if (q.text || q.priority) {
      const phrase=(q.text||"").trim().toLowerCase(), priority=new Set(q.priority);
      const rank=row=>row.name.toLowerCase()===phrase ? 0 : row.name.toLowerCase().startsWith(phrase) ? 1 : 2;
      results.sort((a,b)=>rank(a)-rank(b) || priority.has(b.id)-priority.has(a.id));
    }
    return results;
  }
  async function query(q) {
    if (native) {
      const result=await native.invoke("search_catalog", {local,query:q});
      return {...result,rows:displayNames(result.rows)};
    }
    if (!q.offset && !q.station) previewResults = webSearch(q);
    const all = q.station ? webSearch(q) : previewResults;
    return {total:all.length,rows:displayNames(all.slice(q.offset,q.offset+pageSize))};
  }
  async function picks(q) {
    await ready(false);
    if (native) return (await query(q)).rows;
    return displayNames(webSearch(q).slice(0,pageSize));
  }
  async function teluguPicks() {
    await ready(false);
    return picks(tested ? {ids:testedIds()} : {language:"Telugu",ranked:true});
  }
  async function coverage() {
    await ready(false);
    if (native) return native.invoke("backup_coverage",{local});
    const backups=webRows.filter(row=>row.mirrors>0);
    const independent=backups.filter(row=>new Set(row.streams.map(s=>new URL(s.url).hostname)).size>1);
    return {with_backups:backups.length,multiple_hosts:independent.length};
  }
  function activeIds() {
    const id=$("list").value;
    if (collections[id]) return collectionIds(id);
    return id==="recent" ? recent : id!=="" ? lists[id].ids : undefined;
  }
  function criteria() {
    const q = { text:$("query").value, offset:0 };
    for (const id of filters) q[id] = ["height","score"].includes(id) ? Number($(id).value) : $(id).value;
    q.mirrors=Number(q.mirrormin);
    delete q.mirrormin;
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
    searchTools.parse(q);
    if (q.multilingual) {
      const ids=new Set(collectionIds("multilingual"));
      q.ids=q.ids?q.ids.filter(id=>ids.has(id)):[...ids];
    }
    if (q.language && (q.multilingual || $("list").value==="multilingual") && !q.audio) {
      q.audio=q.language;
      q.language="";
    }
    if (q.audio && (q.multilingual || !guide() && $("list").value==="multilingual")) {
      q.ids=q.ids.filter(id=>collections.multilingual?.languages[id]?.includes(q.audio));
    }
    if (q.language && !guide() && $("list").value==="editions" && !q.audio) {
      q.ids=q.ids.filter(id=>checkedLanguages(id).includes(q.language));
      q.edition=q.language;
      q.language="";
    }
    if (tested && !q.ids && !guide() && (q.language==="Telugu" || q.audio==="Telugu")) q.priority=testedIds();
    return q;
  }
  function downloadList(rows) {
    const body = rows.map(row => {
      const s=playback.preferred(row);
      const headers=Object.entries(s.headers||{}).map(([k,v])=>`#EXTVLCOPT:http-${k==="Referer"?"referrer":k.toLowerCase()}=${v}\n`).join("");
      const audio=preferredAudio(row)==="Telugu" && s.audio?.includes("Telugu") ? "#EXTVLCOPT:audio-language=tel,te,Telugu\n" : "";
      return `#EXTINF:-1,${row.name.replace(/[\r\n]/g," ")}\n${audio}${headers}${s.url}\n`;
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
      if (collections[$("list").value]) await download(collections[$("list").value]);
      else if (native) {
        const routes=Object.fromEntries(ids.filter(id=>testedRoutes(id).length).map(id=>[id,testedRoutes(id)[0]]));
        const telugu=preferredAudio()==="Telugu";
        if (await native.invoke("save_custom",{ids,local,telugu,routes})) notice("Playlist saved");
      } else downloadList(webSearch({ids,text:""}));
    } catch (e) { fail(e); }
  };
  function remember(row) {
    if (!$("keep-history").checked) return;
    const i=recent.indexOf(row.id);
    if (i>=0) recent.splice(i,1);
    recent.unshift(row.id);
    recent.splice(60);
    store("recent",recent);
  }
  function preferredAudio(row={}) {
    if (watching() && current?.audio) return current.audio;
    if (watching() && current?.edition) return current.edition;
    const options=checkedLanguages(row.id);
    if (watching() && options.includes(current?.language)) return current.language;
    if (watching() && $("list").value==="telugu" && tested?.routes[row.id]) return "Telugu";
    if (options.includes($("preferred").value)) return $("preferred").value;
    if (tested?.routes[row.id] && (tab==="home" || options.includes("Telugu"))) return "Telugu";
    if (options.length && collections.editions?.routes[row.id]) return options.includes(row.language)?row.language:options[0];
    if (options.length) return "";
    if (row.language==="Telugu" || $("preferred").value==="Telugu" ||
        watching() && (current?.language==="Telugu" || $("list").value==="telugu")) return "Telugu";
    return (watching() && current?.language) || $("preferred").value || "";
  }
  function play(row, mirror=null, audio=preferredAudio(row)) {
    $("station").close();
    $("error").hidden=true;
    playback.start(row,mirror,remember,downloadList,audio).catch(fail);
  }
  function membership(item,id) {
    const idx=item.ids.indexOf(id);
    if (idx===-1) item.ids.push(id); else item.ids.splice(idx,1);
    store("lists",lists);
    document.dispatchEvent(new CustomEvent("favorites-changed"));
    if (watching() && !guide() && activeIds()===item.ids) {
      const row=document.activeElement.closest(".channel");
      render();
      if (row) resumeFocus=Number(row.dataset.index);
    }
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
    const panel=$("station-tracks"), labels=checkedLanguages(row.id);
    panel.hidden=labels.length<2;
    panel.replaceChildren();
    if (!panel.hidden) {
      const edition=!collections.multilingual?.routes[row.id] && collections.editions?.routes[row.id];
      panel.append(element("strong",edition?"Play a language edition":"Play with audio in"));
      for (const [j,label] of labels.entries()) {
        const choose=button("audio",label,()=>play(row,edition?.[j]??null,label),"secondary");
        choose.type="button";
        panel.append(choose);
      }
    }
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
          navigate("guide");
          $("day").value="week";
          stationFilter=row.id;
          render();
        };
        el.append(btn);
      }
    }).catch(()=>{ if (selected===row) $("playing-now").textContent="TV guide unavailable."; });
    const streams=native ? await native.invoke("channel_info",{local,id:row.id}) : row.streams;
    if (selected!==row) return;
    for (const {stream:s,index:i} of playback.ranked(row,streams)) {
      const line=element("div",null,"actions");
      const label=`${i ? `Backup ${i}` : "Primary"} · ${new URL(s.url).hostname} · ${s.height ? `${s.height}p · `:""}${s.successes}/${s.checks} checks · ${fmt(s.latency)} ms`+
        (checkedAt(row.id,i) ? ` · Playback tested ${new Date(checkedAt(row.id,i)).toLocaleString()}` : "")+
        (s.audio?.length ? ` · ${s.audio.join(", ")}` : " · Audio language unlabelled")+(s.prefer_low?" · Lower rendition":"")+
        (s.url.startsWith("http:") ? " · HTTP (unencrypted)" : "");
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
    const count=testedRoutes(row.id).length;
    if (count) return [languageLabel(row),row.category,`Playback tested · ${count} stream${count===1?"":"s"}`].filter(Boolean).join(" · ");
    return [languageLabel(row),row.country,row.category,row.height && `${row.height}p`,
      row.checks && (row.checks<4 ? `${Math.round(row.checks*row.score/100)}/${row.checks} checks`:`${row.score}%`),row.mirrors && `+${row.mirrors} backup${row.mirrors===1?"":"s"}`].filter(Boolean).join(" · ");
  }
  function card(row,index) {
    const item=element("article",null,"row channel");
    item.style.top=`${index*rowHeight}px`;
    item.dataset.index=index;
    const tile=element("div",null,"tile");
    tile.append(element("span",row.name.split(/\s+/).slice(0,2).map(s=>Array.from(s)[0]).join("").toUpperCase()));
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
    if (row.on_now) subtitle=`Now: ${row.on_now} · ${subtitle}`;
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
      const star=button("heart",`Favorite ${row.name}`,()=>membership(lists[0],row.id));
      star.dataset.favorite=row.id;
      star.setAttribute("aria-pressed",lists[0].ids.includes(row.id));
      controls.append(star);
    }
    const start=button("play",`Play ${row.name}`,()=>play(row));
    playback.preload(start,row);
    playback.preload(text,row);
    controls.append(button("dots",`Details for ${row.name}`,()=>info(row)),start);
    item.append(tile,text,controls);
    return item;
  }

  // Recycle only the visible window and its short overscan. Never append an
  // unbounded set of nodes or pass the whole catalog through Tauri IPC.
  function draw(refresh=false) {
    if (!watching() || !total) return;
    const first=Math.max(0,Math.floor(view.scrollTop/rowHeight)-3);
    if (!refresh && first===lastFirst) return;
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
          // Keep mounted controls focused as the remote crosses a page.
          draw(true);
        }).catch(e=>{ if (version===generation) { pages.delete(offset); fail(e); } });
      }
      const row=pages.get(offset)?.[index-offset];
      if (!reuse.has(index) && row) grid.append(card(row,index));
    }
    for (const offset of pages.keys()) {
      if (offset<first-pageSize*2 || offset>end+pageSize) pages.delete(offset);
    }
    if (resumeFocus!=null) {
      const target=grid.querySelector(`[data-index="${resumeFocus}"] [data-favorite]`);
      if (target && document.activeElement===document.body) target.focus();
      if (target || document.activeElement!==document.body) resumeFocus=null;
    }
  }
  view.onscroll=()=>{
    cancelAnimationFrame(frame);
    frame=requestAnimationFrame(()=>draw());
  };
  window.addEventListener("resize",()=>draw(true));

  async function find(version) {
    try {
      $("matches").textContent=guide() ? "Loading guide…" : "Opening channel index…";
      await ready(false);
      if (guide()) await ready(true);
      if (version!==generation) return;
      current=criteria();
      if (!guide() && !current.ids && current.text && !current.priority)
        current.priority=[...new Set(["multilingual","editions","documentaries"].flatMap(collectionIds))];
      const includeShows=!guide() && current.text && guideSha && !$("lite").checked;
      if (includeShows && guideReady) current.live_at=now();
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
      if (resumeFocus!=null) {
        resumeFocus=Math.min(resumeFocus,total-1);
        if (!total && document.activeElement===document.body) $("reset").focus();
      }
      view.scrollTop=resumeFocus!=null ? Math.max(0,resumeFocus-2)*rowHeight : 0;
      lastFirst=-1;
      const collection=collections[$("list").value];
      $("matches").textContent=`${fmt(total)} ${guide()?"program":"channel"}${total===1?"":"s"}` +
        (total && !guide() && collection ? ` · Audio and video tested ${new Date(collection.checked_at).toLocaleString()}` : "")+
        (result.suggestion ? ` · Showing matches for “${result.suggestion}”` : "") +
        (stationFilter ? " · Single channel" : "");
      $("export").lastChild.textContent=$("list").value==="telugu" ? "Save Telugu M3U" : collection ? "Save collection M3U" : "Export list";
      $("export").hidden=guide() || !activeIds()?.length || !total;
      if (!total) {
        let message="No results. Try another search or reset the filters.";
        if (tab==="favorites" && !lists[0].ids.length) message="Tap the heart on a channel to save it here.";
        else if (!guide() && [current.audio,current.language].includes("Telugu") &&
                 ($("list").value==="documentaries" || current.category==="Documentary" ||
                  /\b(bbc earth|history tv18|discovery|national geographic)\b/i.test(current.text)))
          message="No matching documentary has verified Telugu audio in this library. The published library is checked every 12 hours.";
        else if (current.audio==="Telugu") message="No matching streams with labelled Telugu audio. Search Telugu to include dedicated channels.";
        grid.append(element("p",message,"empty"));
      }
      draw();
      // Do not hold channel results behind a guide download on first search.
      if (includeShows && !current.live_at) ready(true).then(()=>{
        if (version===generation && guideReady && !view.scrollTop && !grid.contains(document.activeElement)) find(version);
      }).catch(()=>{ /* cached channels remain searchable without listings */ });
    } catch (e) {
      if (version===generation) { $("matches").textContent=String(e); grid.replaceChildren(); }
    }
  }
  function renderWatch() {
    const active=watching();
    resumeFocus=null;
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
    $("list").hidden=guide() || tab==="favorites";
    if (!library) { $("matches").textContent="Waiting for the library…"; return true; }
    debounce=setTimeout(()=>find(version),$("query").value ? 35 : 0);
    return true;
  }
  function resetFilters() {
    stationFilter="";
    $("query").value="";
    for (const key of [...filters,"list","day"]) $(key).selectedIndex=0;
    showActiveFilters();
  }
  $("reset").onclick=()=>{ resetFilters(); if(tab==="favorites") $("list").value="0"; render(); };
  $("filter-toggle").onclick=()=>{
    $("advanced").hidden=!$("advanced").hidden;
    $("filter-toggle").setAttribute("aria-expanded",!$("advanced").hidden);
    draw(true);
  };
  function showActiveFilters() {
    const n=[...$("advanced").children].filter(control=>control.selectedIndex>0).length;
    $("filter-toggle").querySelector("span").textContent=n?`Filters (${n})`:"Filters";
  }
  $("filters").onchange=()=>{showActiveFilters();render();};
  setInterval(()=>{ if (guide() && !document.hidden && !view.scrollTop && !document.querySelector("dialog[open]")) { fillDays(); render(); } },60000);
  document.addEventListener("keydown",e=>{
    if (document.querySelector("dialog[open]") || e.target.matches("input,select")) return;
    if (e.key==="/") { e.preventDefault(); $("query").focus(); return; }
    const row=e.target.closest(".channel");
    if (row && ["ArrowDown","ArrowUp"].includes(e.key)) {
      const index=Number(row.dataset.index)+(e.key==="ArrowDown"?1:-1);
      const item=grid.querySelector(`[data-index="${index}"]`);
      if (item) {
        e.preventDefault();
        const column=[...row.querySelectorAll("button")].indexOf(e.target);
        (item.querySelectorAll("button")[column]||item.querySelector(".details")).focus();
      }
    } else if (["ArrowLeft","ArrowRight"].includes(e.key)) {
      const group=e.target.closest(".channel,nav");
      if (!group) return;
      const items=[...group.querySelectorAll("button")];
      const target=items[items.indexOf(e.target)+(e.key==="ArrowRight"?1:-1)];
      if (target) { e.preventDefault(); target.focus(); }
    }
  });
  return {catalog,render:renderWatch,store,read,picks,play,info,resetFilters,recent,coverage,testedIds,testedRoutes,teluguPicks,preferredAudio,languageLabel,collectionIds,checkedLanguages,
    favorites:()=>lists[0].ids,isFavorite:id=>lists[0].ids.includes(id),favorite:id=>membership(lists[0],id)};
})();
