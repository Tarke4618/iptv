"use strict";

// Own the presentation for one viewing session. Switching mirrors replaces
// the media source without resetting the controls, screen size or orientation.
function openScreen(video, onClose) {
  const dialog=$("web-player"), screenBox=$("screen");
  const events=new AbortController();
  const listen=(node,name,fn)=>node.addEventListener(name,fn,{signal:events.signal});
  const mobile=matchMedia("(pointer:coarse)").matches || /Android|iPhone|iPod|iPad/.test(navigator.userAgent);
  const stage=$("player-stage"), fullscreen=()=>document.fullscreenElement===stage;
  let hideTimer, waiting=true, locked=false, userVolume=video.volume;
  let mode=$("picture").value || watch.read("picture","Smart");
  const modes=["Smart","Fit","Fill"];
  if (!modes.includes(mode)) mode="Smart";
  function fit() {
    const image=video.videoWidth/video.videoHeight, box=screenBox.clientWidth/screenBox.clientHeight;
    // At most 4% per edge in Smart. Protect tickers on 4:3 and wide devices.
    const fill=mode==="Fill" || mode==="Smart" && Math.min(image/box,box/image)>=.92;
    video.style.objectFit=fill?"cover":"contain";
    $("fit-mode").querySelector("span").textContent=mode;
    $("fit-mode").setAttribute("aria-label",`Picture size: ${mode}. Change fit`);
    $("resolution").textContent=video.videoHeight ? `${video.videoHeight}p` : "";
  }
  function nextFit() {
    mode=modes[(modes.indexOf(mode)+1)%modes.length];
    watch.store("picture",mode);
    fit();
    show();
  }
  function show() {
    clearTimeout(hideTimer);
    screenBox.classList.remove("idle");
    if (!video.paused && !waiting && $("retry").hidden && !document.activeElement?.matches("#screen select"))
      hideTimer=setTimeout(()=>screenBox.classList.add("idle"),3200);
  }
  function busy(value) {
    waiting=value;
    $("buffering").hidden=!value;
    show();
  }
  function symbol(id,name,label) {
    $(id).replaceChildren(icon(name));
    $(id).setAttribute("aria-label",label);
    $(id).title=label;
  }
  function playState() {
    symbol("toggle-video",video.paused?"play":"pause",video.paused?"Play":"Pause");
    show();
  }
  function toggle() {
    if (video.paused) video.play().catch(()=>busy(false));
    else video.pause();
  }
  function volume() {
    const quiet=video.muted || !video.volume;
    symbol("toggle-mute",quiet?"silent":"volume",quiet?"Unmute":"Mute");
    $("loudness").value=quiet?0:video.volume;
    if (video.volume) userVolume=video.volume;
  }
  function mute() {
    if (!video.volume) {video.volume=userVolume||1;video.muted=false;}
    else video.muted=!video.muted;
  }
  const slider=$("live-position");
  function time() {
    const ranges=video.seekable;
    const start=ranges.length?ranges.start(ranges.length-1):0;
    const end=ranges.length?ranges.end(ranges.length-1):0;
    slider.disabled=end-start<2;
    slider.min=start;
    slider.max=end||1;
    slider.value=slider.disabled?1:video.currentTime;
    const delay=Math.max(0,Math.floor(end-video.currentTime));
    const behind=delay>15 && !slider.disabled;
    $("go-live").classList.toggle("behind",behind);
    slider.setAttribute("aria-valuetext",behind?`${delay} seconds behind live`:"Live");
    slider.style.setProperty("--watched",`${slider.disabled?100:100*(slider.valueAsNumber-start)/(end-start)}%`);
  }
  function captions() {
    const list=Array.from(video.textTracks).filter(t=>["captions","subtitles"].includes(t.kind));
    const menu=$("captions");
    menu.hidden=!list.length;
    menu.replaceChildren(new Option("CC off",""),...list.map((t,i)=>new Option(t.label || searchTools.language(t.language) || `CC ${i+1}`,i)));
    menu.selectedIndex=1+list.findIndex(t=>t.mode==="showing");
    menu.onchange=()=>list.forEach((t,i)=>{t.mode=menu.selectedIndex===i+1?"showing":"disabled";});
  }
  function unlock() {
    if (!locked) return;
    locked=false;
    try { screen.orientation.unlock(); } catch { /* orientation API unavailable */ }
  }
  async function changeScreen() {
    symbol("fullscreen",fullscreen()?"shrink":"expand",fullscreen()?"Exit fullscreen":"Fullscreen");
    if (!fullscreen()) unlock();
    else if (mobile && screen.orientation?.lock) {
      try {
        await screen.orientation.lock("landscape");
        locked=true;
        if (events.signal.aborted || !fullscreen()) unlock();
      } catch { /* CSS handles phones without orientation lock. */ }
    }
    fit();
  }
  async function expand() {
    try {
      if (fullscreen()) await document.exitFullscreen();
      else if (stage.requestFullscreen) await stage.requestFullscreen({navigationUI:"hide"});
      else video.webkitEnterFullscreen?.();
    } catch { /* The modal remains usable when fullscreen is disallowed. */ }
  }
  listen($("leave-player"),"click",()=>dialog.close());
  listen($("fit-mode"),"click",nextFit);
  listen($("fullscreen"),"click",expand);
  listen(document,"fullscreenchange",changeScreen);
  listen($("toggle-video"),"click",toggle);
  listen($("toggle-mute"),"click",mute);
  listen($("loudness"),"input",e=>{video.volume=e.target.valueAsNumber;video.muted=false;});
  listen(slider,"input",()=>{if (!slider.disabled) video.currentTime=slider.valueAsNumber;});
  listen($("go-live"),"click",()=>{
    if (!slider.disabled) video.currentTime=Math.max(Number(slider.min),Number(slider.max)-2);
    if (video.paused) toggle();
  });
  listen(video,"timeupdate",time);
  listen(video,"volumechange",volume);
  listen(video,"play",playState);
  listen(video,"pause",()=>{busy(false);playState();});
  listen(video,"playing",()=>busy(false));
  listen(video,"waiting",()=>busy(true));
  listen(video,"resize",fit);
  listen(video,"emptied",()=>{time();fit();captions();playState();});
  for (const event of ["addtrack","removetrack"]) listen(video.textTracks,event,captions);
  // A tap blurs the last control before click fires. Its focusout handler
  // reveals the controls, so remember whether this tap was meant to wake them.
  let wakeControls=false;
  listen(video,"pointerdown",()=>{wakeControls=screenBox.classList.contains("idle");});
  listen(video,"click",()=>{
    if (!mobile) toggle();
    else if (wakeControls || screenBox.classList.contains("idle") || video.paused) show();
    else screenBox.classList.add("idle");
    wakeControls=false;
  });
  listen(screenBox,"pointermove",e=>{if (e.pointerType==="mouse") show();});
  for (const event of ["focusin","focusout","input","change"]) listen(screenBox,event,show);
  listen(screenBox,"keydown",e=>{
    show();
    if (e.target.matches("select,input") || e.altKey || e.ctrlKey || e.metaKey) return;
    const action={f:expand,z:nextFit,m:mute," ":toggle,Escape:()=>dialog.close()}[e.key.length===1?e.key.toLowerCase():e.key];
    if (action && !e.repeat) { e.preventDefault();action(); }
  });
  const size=new ResizeObserver(fit);
  size.observe(screenBox);
  dialog.onclose=()=>{
    events.abort();
    clearTimeout(hideTimer);
    size.disconnect();
    if (fullscreen()) document.exitFullscreen().catch(()=>{});
    unlock();
    $("captions").onchange=null;
    onClose();
  };
  dialog.classList.toggle("phone",mobile);
  dialog.showModal();
  volume();fit();time();playState();captions();changeScreen();
  if (mobile && document.fullscreenEnabled) expand();
  return {busy};
}
