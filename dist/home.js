"use strict";

// Editorial artwork, always resolved against the active library. Never bind a
// tile to a hard-coded playback URL or invent a program when listings expire.
const homePage=(()=>{
  const features=[
    ["WildEarth","wild","Wildlife","Join the guides on a live safari through the African wilderness."],
    ["World Surf League 24/7","surf","Sports","Follow the world’s best surfers into the waves, from championship heats to unforgettable rides."],
    ["Travelxp","travel","Travel","Discover mountain villages, coastal escapes and the people behind the world’s most remarkable places."],
    ["Space Live","space","Science","See Earth from a new perspective, high above the atmosphere."],
    ["FIFA+","stadium","Sports","Explore the world of football with classic matches, player stories and tournament highlights."]
  ];
  const picks=[
    ["Red Bull TV","ride","Sports"],["BBC News","news","News"],["MovieSphere","movie","Movies"],
    ["Vevo Pop","concert","Music"],["Adventure Earth","earth","Documentary"],["Space Live","space","Science"],
    ["Tastemade","kitchen","Cooking"],["Racing America","race","Sports"],["Real Wild","animals","Wildlife"]
  ];
  const sport=[
    ["FIFA+","football"],["The NBA Channel","basketball"],["Cricket Gold","cricket"],["SPEEDVISION","speed"],
    ["World Surf League 24/7","coast"],["Trace Sport Stars","sport"],["beIN Sports Xtra","arena"],["Sportsgrid","field"]
  ];
  const explore=[
    ["Travelxp","travel","Travel"],["Qello Concerts by Stingray","night","Music"],["Bloomberg Originals","business","Business"],
    ["BBC Food","food","Cooking"],["Outdoor America","summit","Outdoors"],["Action Hollywood Movies","media","Movies"],
    ["NBC News NOW","city","News"],["VEEPS Concert Pass","shows","Music"],["Game Show Central","gaming","Entertainment"]
  ];
  const telugu=[
    ...(native ? [["Discovery Channel India","earth"]] : []),
    ["ETV Telugu HD","shows"],["TV9 Telugu","news"],["Star Maa HD","media"],
    ["ETV Cinema HD","movie"],["NTV Telugu","city"],["Star Maa Movies HD","night"],
    ["ETV Music","concert"],["ETV Andhra Pradesh","news"],["ETV Telangana","city"],
    ["V6 News"],["Sakshi TV"],["ABN Andhra Jyoti"],["TV5 News"],["DD Saptagiri"],["DD Yadagiri"]
  ];
  const docs=[
    ["Discovery Channel India","earth"],["Sony BBC Earth HD","animals"],["History TV18 HD","summit"],["Discovery Channel HD","coast"],
    ["National Geographic","travel"],["BBC Earth","earth"],["Nat Geo Predators","wild"],
    ["Discovery Science","space"],["Discovery Turbo","race"],["Discovery World HD","surf"],
    ["Animal Planet Latin America HD","animals"],["CGTN Documentary","city"],["Mythbusters","speed"],
    ["PBS Nature","summit"],["Science is Amazing","space"]
  ];
  const docRank=new Map(docs.map(([name],i)=>[name,i]));
  const artwork=new Map([...picks,...sport,...explore,...features,...docs].map(([name,key])=>[name,key]));
  const forGenre={News:"news",Sports:"stadium",Movies:"media",Music:"concert",Travel:"travel",Documentary:"earth",
    Cooking:"kitchen",Business:"business",Entertainment:"shows",Kids:"gaming",Weather:"space"};
  let generation=0,slides=[],slide=0;
  const art=(row,image)=>image||artwork.get(row.name)||(!row.logo && forGenre[row.category]);
  const live=()=>element("span","Live","live");
  function heart(row,label=false) {
    const btn=button("heart",`Favorite ${row.name}`,()=>watch.favorite(row.id),label?"save":"square");
    btn.dataset.favorite=row.id;
    if (label) btn.replaceChildren(icon("heart"),element("span"));
    updateHeart(btn);
    return btn;
  }
  function updateHeart(btn) {
    const saved=watch.isFavorite(btn.dataset.favorite);
    btn.setAttribute("aria-pressed",saved);
    if (btn.classList.contains("save")) btn.querySelector("span").textContent=saved?"Favorited":"Favorite";
  }
  document.addEventListener("favorites-changed",()=>document.querySelectorAll("[data-favorite]").forEach(updateHeart));
  function picture(row,image) {
    const key=art(row,image);
    const background=element("div",null,"scene");
    if (key && !$("lite").checked) {
      const img=element("img");
      img.src=`art/${key}.webp`;
      img.alt="";
      img.loading="lazy";
      background.append(img);
    } else {
      background.classList.add("monogram");
      background.dataset.tone=row.id.charCodeAt(0)%5;
      background.append(element("span",Array.from(row.name).slice(0,2).join("").toUpperCase()));
      if (/^https:\/\//i.test(row.logo) && !$("lite").checked) {
        const logo=element("img");
        logo.onload=()=>background.replaceChildren(logo);
        logo.alt="";logo.referrerPolicy="no-referrer";
        if (native) native.invoke("logo",{id:row.id,local}).then(src=>{ if (src) logo.src=src; }).catch(()=>{});
        else logo.src=row.logo;
      }
    }
    return background;
  }
  function feature() {
    const {row,image,genre,description}=slides[slide];
    const scene=picture(row,image);
    const img=scene.querySelector("img");
    if (img) { img.loading="eager"; img.fetchPriority="high"; }
    const content=element("div",null,"feature-info");
    const type=element("div",null,"feature-type");
    type.append(live(),element("span","Spotlight"));
    const meta=element("div",null,"meta");
    for (const value of [genre||row.category,watch.languageLabel(row),searchTools.regionName(row.country)].filter(Boolean))
      meta.append(element("span",value));
    if (row.height) meta.append(element("span",`${row.height}p`,"quality"));
    const actions=element("div",null,"actions");
    const start=button("play","Watch live",()=>watch.play(row),"primary");
    playback.preload(start,row);
    actions.append(start,heart(row,true),
      button("info",`Details for ${row.name}`,()=>watch.info(row)));
    content.append(type,element("h1",row.name,row.name.length>15?"long-title":""),meta);
    if (description) content.append(element("p",description));
    content.append(actions);
    $("feature").replaceChildren(scene,content);
    $("spotlight").classList.remove("loading");
    $("slides").hidden=slides.length<=1;
    for (const [i,dot] of [...$("positions").children].entries()) dot.setAttribute("aria-pressed",i===slide);
  }
  function move(delta) {slide=(slide+delta+slides.length)%slides.length;feature();}
  $("prev").onclick=()=>move(-1);
  $("next-slide").onclick=()=>move(1);
  function card({row,image,genre}) {
    const card=element("article",null,"poster");
    const open=element("button",null,"cover");
    open.setAttribute("aria-label",`Watch ${row.name}`);
    open.onclick=()=>watch.play(row);
    const badge=element("span",null,"play-badge");
    badge.append(icon("play"));
    open.append(picture(row,image),live(),badge);
    const details=element("button",null,"caption");
    details.onclick=()=>watch.info(row).catch(fail);
    details.title=`Details for ${row.name}`;
    const name=element("strong",row.name);
    if (watch.testedRoutes(row.id).length) {
      name.title="Playback tested";
      name.append(icon("check"));
    }
    details.append(name,element("small",[genre||row.category,watch.languageLabel(row)].filter(Boolean).join("  ·  ")));
    card.append(open,details,heart(row));
    playback.preview(open,row);
    return card;
  }
  function shelf(title,items,filters={}) {
    if (!items.length) return;
    const section=element("section",null,"shelf");
    const heading=element("div",null,"heading");
    const rail=element("div",null,"rail");
    const controls=element("div",null,"actions");
    const all=element("button","View all","see-all");
    all.append(icon("right"));
    all.onclick=()=>navigate("channels",{filters});
    controls.append(all);
    for (const [name,direction] of [["left",-1],["right",1]]) {
      const scroll=button(name,`${direction<0?"Previous":"Next"} ${title}`,()=>{
        const step=rail.children[1].offsetLeft-rail.firstChild.offsetLeft;
        const end=rail.scrollWidth-rail.clientWidth;
        const offset=rail.scrollLeft+step*Math.max(1,Math.floor(rail.clientWidth/step))*direction;
        rail.scrollTo({left:direction<0 && rail.scrollLeft<1 ? end : direction>0 && rail.scrollLeft>=end-1 ? 0 : offset,
          behavior:$("reduce-motion").checked || matchMedia("(prefers-reduced-motion: reduce)").matches?"instant":"smooth"});
      });
      if (items.length>1) controls.append(scroll);
    }
    heading.append(element("h2",title),controls);
    rail.append(...items.map(card));
    section.append(heading,rail);
    $("shelves").append(section);
  }
  function categories(language) {
    const section=element("section",null,"shelf genres");
    const rail=element("div",null,"rail");
    const filters={News:"news",Sports:"sports",Movies:"movies",Music:"music",Documentary:"globe",Travel:"layers",Entertainment:"tv"};
    for (const [category,symbol] of Object.entries(filters)) {
      const item=button(symbol,category,()=>navigate("channels",{filters:{category,language}}),"genre");
      rail.append(item);
    }
    section.append(element("h2","Browse by category"),rail);
    $("shelves").append(section);
  }
  async function render() {
    const version=++generation;
    const language=$("preferred").value;
    const lite=$("lite").checked;
    const target=$("shelves");
    playback.stopPreview();
    try {
      if (!library.stations) {navigate("featured");return;}
      const names=[...artwork.keys()];
      const featured=lite || language==="Telugu" ? [] : await watch.picks({names,language:language||"English",ranked:true});
      if (version!==generation || tab!=="home") return;
      const byName=new Map();
      for (const row of featured) if (!byName.has(row.name.toLowerCase())) byName.set(row.name.toLowerCase(),row);
      function resolve(collection) {
        return collection.map(([name,image,genre,description])=>({
          row:byName.get(name.toLowerCase()),image,genre,description
        })).filter(entry=>entry.row);
      }
      const showTelugu=(!language || language==="Telugu") && (library.languages.Telugu || library.special.telugu_tested || library.special.telugu_hub?.count);
      // An offline native sync can fall back to a different saved bundle.
      // Resolve the checked IDs only after the active catalog is known.
      const regional=showTelugu ? await watch.teluguPicks() : [];
      if (version!==generation || tab!=="home") return;
      const checked=watch.testedIds();
      const liveCollections=["documentaries","multilingual","editions"];
      const [recent,favorites,top,...sets]=await Promise.all([
        watch.recent.length?watch.picks({ids:watch.recent.slice(0,16)}):[],
        watch.favorites().length?watch.picks({ids:watch.favorites().slice(-16).reverse()}):[],
        language==="Telugu" && regional.length ? [] : featured.length<10 || language?watch.picks({ranked:true,language}):[],
        ...liveCollections.map(key=>{
          const ids=watch.collectionIds(key).sort((a,b)=>
            Number(watch.checkedLanguages(b).includes(language))-Number(watch.checkedLanguages(a).includes(language)));
          return ids.length?watch.picks({ids:ids.slice(0,key==="documentaries"?24:14)}):[];
        })
      ]);
      if (version!==generation || tab!=="home") return;
      const regionalRows=new Map();
      for (const row of regional) {
        const name=row.name.replace(/\s+HD$/i,"").toLowerCase();
        if (!regionalRows.has(name)) regionalRows.set(name,row);
      }
      const highlights=[];
      for (const [name,image] of telugu) {
        const key=name.replace(/\s+HD$/i,"").toLowerCase();
        const row=regionalRows.get(key);
        if (row) { highlights.push({row,image});regionalRows.delete(key); }
      }
      for (const row of regionalRows.values()) highlights.push({row});
      slides=resolve(features);
      if (language==="Telugu" && highlights.length) slides=highlights.slice(0,5);
      if (!slides.length) slides=top.slice(0,5).map(row=>({row}));
      if (!slides.length) slides=resolve(picks).slice(0,5);
      if (!slides.length) throw new Error("No channels match your home language. Choose another language in Settings.");
      slide=Math.min(slide,slides.length-1);
      $("positions").replaceChildren(...slides.map(({row},index)=>{
        const dot=element("button");
        dot.setAttribute("aria-label",`Show ${row.name}`);
        dot.onclick=()=>{slide=index;feature();};
        return dot;
      }));
      feature();
      target.replaceChildren();
      shelf("Recently watched",recent.map(row=>({row})),{list:"recent"});
      shelf("Your favorites",favorites.map(row=>({row})),{list:"0"});
      shelf("Live in Telugu",highlights.slice(0,15),
        checked.length?{list:"telugu"}:{language:"Telugu"});
      const headings=["Live documentaries","Switch audio language","Language editions"];
      sets.forEach((rows,i)=>{
        if (liveCollections[i]==="documentaries") {
          const rank=row=>docRank.get(row.name)??docs.length;
          const preferred=row=>watch.checkedLanguages(row.id).includes(language) ||
            language==="Telugu" && checked.includes(row.id);
          rows.sort((a,b)=>Number(preferred(b))-Number(preferred(a)) || rank(a)-rank(b));
        }
        shelf(headings[i],rows.map(row=>({row})),{list:liveCollections[i]});
      });
      const selected=resolve(picks);
      const showTop=language || selected.length<5;
      if (language==="Telugu" && highlights.length) {
        for (const category of ["Documentary","News","Entertainment","Movies","Kids","Sports","Music","Religious"]) {
          const items=highlights.filter(({row})=>row.category===category).slice(0,12);
          shelf(category,items,checked.length?{category,list:"telugu"}:{category,language});
        }
      } else {
        shelf(language?`Live in ${language}`:"Top picks",showTop && top.length?top.slice(0,12).map(row=>({row})):selected,{language});
      }
      categories(language);
      shelf("Live sports",resolve(sport).map(item=>({...item,genre:"Sports"})),{category:"Sports",language});
      shelf("Discover more",resolve(explore),{language});
      const seed=[...favorites,...recent].find(row=>forGenre[row.category] && (!language || language===row.language));
      if (seed && !lite) {
        const filters={category:seed.category,language:seed.language};
        const seen=new Set([...recent,...favorites,...featured].map(row=>row.name));
        const similar=await watch.picks({...filters,ranked:true}).catch(()=>[]);
        if (version!==generation || tab!=="home") return;
        shelf(`More like ${seed.name}`,similar.filter(row=>{
          if (seen.has(row.name)) return false;
          seen.add(row.name);
          return true;
        }).slice(0,10).map(row=>({row})),filters);
      }
    } catch (e) {
      if (version!==generation || tab!=="home") return;
      target.replaceChildren();
      $("slides").hidden=true;
      $("spotlight").classList.remove("loading");
      const message=element("div",null,"feature-info");
      message.append(element("h1","Live TV"),element("p",String(e)),
        button("sync","Try again",()=>load(local),"primary"));
      $("feature").replaceChildren(message);
    }
  }
  return {render};
})();

// Directional focus for TV remotes, including controls in dialogs and rails.
document.addEventListener("keydown",e=>{
  if (e.key==="Enter" && e.target.matches("input[type=checkbox]")) {
    e.preventDefault();
    if (!e.repeat) e.target.click();
    return;
  }
  if (e.defaultPrevented || !["ArrowDown","ArrowUp","ArrowLeft","ArrowRight"].includes(e.key)) return;
  if (e.target.matches("video") || (e.target.matches("select") && !$("tv-mode").checked) ||
      (e.target.matches("input:not([type=checkbox])") && !["ArrowDown","ArrowUp"].includes(e.key))) return;
  const root=document.querySelector("dialog[open]")||document;
  const items=[...root.querySelectorAll("button:enabled,input:enabled,select:enabled")].filter(el=>el.getClientRects().length);
  const current=e.target;
  if (!items.includes(current)) {
    e.preventDefault();
    (items.find(el=>el.matches(".feature-info .primary,.channel .details"))||items[0])?.focus();
    return;
  }
  const horizontal=["ArrowLeft","ArrowRight"].includes(e.key);
  const sign=["ArrowRight","ArrowDown"].includes(e.key)?1:-1;
  const pos=el=>{
    const r=el.getBoundingClientRect();
    return horizontal ? [r.x+r.width/2,r.y+r.height/2] : [r.y+r.height/2,r.x+r.width/2];
  };
  const [x,y]=pos(current);
  let best,cost=Infinity;
  for (const el of items) {
    const [a,b]=pos(el),distance=sign*(a-x),cross=Math.abs(b-y);
    if (distance<4 || cross>distance*2+100) continue;
    const score=distance+cross*2;
    if (score<cost) {best=el;cost=score;}
  }
  if (best) {
    e.preventDefault();
    best.focus({preventScroll:true});
    best.scrollIntoView({block:"nearest",inline:"nearest"});
  }
});
