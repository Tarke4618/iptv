"use strict";

// Parse the same editable query in the browser and in the native WebView.
const searchTools = (() => {
  const regions=new Map([["uk","GB"],["usa","US"],["uae","AE"],["great britain","GB"]]);
  const languages=new Map();
  const audioCodes=new Map();
  const languageNames=typeof Intl.DisplayNames==="function" && new Intl.DisplayNames(["en"],{type:"language"});
  function language(value) {
    const key=value.trim().toLowerCase();
    if (/^(?:te|tel|telugu|తెలుగు)(?:$|[-_ (])/.test(key)) return "Telugu";
    if (languages.has(key)) return languages.get(key);
    const code=key.split(/[-_]/)[0];
    if (audioCodes.has(code)) return audioCodes.get(code);
    if (languageNames && /^[a-z]{2,3}$/.test(code)) return languageNames.of(code)||value;
    return value;
  }
  const localNames = {
    "తెలుగు":"Telugu","தமிழ்":"Tamil","हिन्दी":"Hindi","हिंदी":"Hindi","தமிழ் மொழி":"Tamil",
    "বাংলা":"Bengali","ಕನ್ನಡ":"Kannada","മലയാളം":"Malayalam","日本語":"Japanese",
    "español":"Spanish","français":"French","deutsch":"German","русский":"Russian",
    "中文":"Chinese","العربية":"Arabic","português":"Portuguese","italiano":"Italian"
  };
  const genres = {
    News:/\b(news|noticias|notícias|nachrichten|actualités)\b/i,
    Sports:/\b(sports?|deportes|cricket|football|soccer|tennis|racing|basketball|golf|boxing|espn)\b/i,
    Movies:/\b(movies?|cinema|films?|cine|películas)\b/i,
    Music:/\b(music|musica|música|musik|hits|concerts)\b/i,
    Kids:/\b(kids|children|cartoons?|infantil)\b/i,
    Documentary:/\b(docs|documentary|documentaries|documentales|wildlife|nature|history|infotainment|bbc earth|nat(ional)? ?geo(graphic)?|discovery|animal planet)\b/i,
    Travel:/\b(travel|adventure|viajes)\b/i, Cooking:/\b(food|cooking|kitchen)\b/i,
    Religious:/\b(religious|faith|church|gospel|bhakti|islamic)\b/i,
    Business:/\b(business|finance|markets)\b/i, Weather:/\b(weather|meteo)\b/i,
    Entertainment:/\bentertainment\b/i, Comedy:/\bcomedy\b/i, Drama:/\bdrama\b/i, Series:/\bseries\b/i
  };
  const fold=value=>value.toLowerCase().normalize("NFKD").replace(/[\u0300-\u036f]/g,"");
  function configure(data) {
    for (const code of Object.keys(data.countries)) {
      if (region && /^[A-Z]{2}$/.test(code) && code!=="UK") regions.set(region.of(code).toLowerCase(),code);
    }
    for (const [name,code] of Object.entries({"united states":"US","united kingdom":"GB","india":"IN","south korea":"KR","russia":"RU"}))
      regions.set(name,code);
    languages.clear();
    for (const lang of Object.keys(data.languages)) languages.set(lang.toLowerCase(),lang);
    audioCodes.clear();
    for (const [lang,codes] of Object.entries(data.audio_codes||{})) {
      languages.set(lang.toLowerCase(),lang);
      for (const code of codes) audioCodes.set(code,lang);
    }
    if (data.special.telugu_tested || data.special.telugu_hub?.count) languages.set("telugu","Telugu");
    for (const [name,lang] of Object.entries(localNames)) if (languages.has(lang.toLowerCase())) languages.set(name,lang);
  }
  const country=value=>regions.get(value.toLowerCase()) || value;
  const regionName=code=>region && /^[A-Z]{2}$/.test(code) ? region.of(code) : code;
  function category(name,value) {
    if (!value || /^(undefined|uncategorized|unknown|other|vidaa|usa pluto)$/i.test(value)) {
      return Object.keys(genres).find(g=>genres[g].test(name)) || "Unclassified";
    }
    if (/[,;]/.test(value) && !value.includes("&amp;")) return value;
    return Object.keys(genres).find(g=>genres[g].test(value)) || value.replaceAll("&amp;","&");
  }
  function parse(q) {
    let text=q.text.trim().toLowerCase();
    if (q.stop && /^(event|program):/.test(text)) {
      q.titles_only=true;
      q.text=text.replace(/^(event|program):\s*/,"").replace(/^"|"$/g,"");
      return q;
    }
    if (!text || /^".*"$/.test(text)) { q.text=text.replace(/^"|"$/g,""); return q; }
    text=text.replace(/\b(?:multi[- ]?(?:audio|lingual|language)|dual[- ]?audio)\b/g,()=>{q.multilingual=true;return " ";});
    const quality={"4k":2160,"uhd":2160,"2160p":2160,"1080p":1080,"fhd":1080,"full hd":1080,"720p":720,"hd":720};
    text=text.replace(/\b(full hd|fhd|uhd|hd|4k|2160p|1080p|720p)\b/g,(_,key)=>{
      q.height=Math.max(q.height||0,quality[key]); return " ";
    }).replace(/\b(?:(\d+|one|two|three|multiple)\+?\s+)?(?:working\s+)?(?:backups?|mirrors?)\b/g,(_,n)=>{
      const amount=({one:1,two:2,three:3,multiple:2})[n] || Number(n) || 1;
      q.mirrors=Math.max(q.mirrors||0,Math.min(1000,amount)); return " ";
    }).replace(/\b(reliable|stable)\b/g,()=>{q.score=Math.max(q.score||0,90);return " ";});
    text=text.replace(/(?:^|\s)(audio|country|language|category):("[^"]+"|\S+)/g,(_,key,raw)=>{
      const value=raw.replaceAll('"',"");
      if (key==="country") q.country=country(value.length===2?value.toUpperCase():value);
      else if (key==="category") q.category=category("",value);
      else q[key]=language(value);
      return " ";
    });
    if (regions.has(text.trim())) { q.country=country(text.trim()); text=""; }
    const words=text.split(/\s+/).filter(Boolean), keep=[];
    for (let i=0;i<words.length;i++) {
      const word=words[i], lang=languages.get(word);
      if (lang && ["audio","commentary"].includes(words[i+1])) {q.audio=lang;i++;continue;}
      if (lang && !q.language) { q.language=lang; continue; }
      const pair=words.slice(i,i+2).join(" ");
      if (!q.country && i+1<words.length && regions.has(pair)) { q.country=country(pair);i++;continue; }
      if (!q.country && (regions.has(word) || word==="us" || word==="gb")) {
        q.country=country(word.length===2?word.toUpperCase():word); continue;
      }
      if (/\s/.test(q.text.trim()) && !q.stop && /^(find|show|me|in|with|from|on|live|channels?|please)$/.test(word)) continue;
      if (!q.category && /^(movies?|films?|documentaries|sports?)$/.test(word)) {
        q.category=category("",word); continue;
      }
      keep.push(word);
    }
    q.text=keep.join(" ").replace(/\bnat ?geo\b/g,"national geographic").replace(/\bhistory tv 18\b/g,"history tv18");
    return q;
  }
  $("search-help").onclick=()=>$("tips").showModal();
  for (const text of ["Multi audio","Telugu news in HD","audio:Telugu","Sports with 2 backups","language:English 1080p","country:IN music","audio:Spanish","event:football"]) {
    const sample=element("button",text);
    sample.type="button";
    sample.onclick=()=>{
      $("tips").close();
      if (text.startsWith("event:")) navigate("guide",{text,filters:{day:"week"}});
      else navigate("channels",{text});
    };
    $("examples").append(sample);
  }
  const Speech=window.SpeechRecognition || window.webkitSpeechRecognition;
  const android=native && /Android/i.test(navigator.userAgent);
  if (android || Speech) {
    const voice=$("voice");
    voice.hidden=false;
    function search(text) {
      if (!text) return;
      $("query").value=text;
      $("query").dispatchEvent(new Event("input"));
    }
    voice.onclick=async ()=>{
      if (android) {
        voice.disabled=true;
        try { search((await native.invoke("voice_search")).text); }
        catch { notice("Speech recognition unavailable on this device."); }
        finally { voice.disabled=false; }
        return;
      }
      const mic=new Speech();
      mic.lang=navigator.language;
      mic.onstart=()=>{voice.disabled=true;notice("Listening…");};
      mic.onerror=()=>notice("Voice search unavailable. Check microphone access.");
      mic.onend=()=>{voice.disabled=false;};
      mic.onresult=e=>search(e.results[0][0].transcript);
      try { mic.start(); } catch { notice("Speech recognition unavailable on this device."); }
    };
  }
  return {parse,configure,country,category,language,regionName,fold,genres};
})();
