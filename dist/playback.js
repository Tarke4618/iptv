"use strict";

const playback = (() => {
  let libraryPromise, cancelPreview, warmTimer, connection, session=0;
  const nativeHls=video=>video.canPlayType("application/vnd.apple.mpegurl");
  const canPreview=!native || !!nativeHls(element("video"));
  const canWarm=()=>!$("low").checked && !$("lite").checked && !navigator.connection?.saveData && !document.hidden;
  function preload(control,row) {
    function schedule() {
      clearTimeout(warmTimer);
      if (!canWarm()) return;
      warmTimer=setTimeout(()=>{
        if (!control.isConnected || !control.getClientRects().length || !canWarm() || document.querySelector("dialog[open]")) return;
        if (native) {
          if (row.mirrors) native.invoke("preload_channel",{id:row.id,local}).catch(()=>{});
        } else {
          const url=preferred(row).url;
          if (!/^https?:\/\//i.test(url)) return;
          connection?.remove();
          connection=element("link");
          connection.rel="preconnect";
          connection.href=new URL(url).origin;
          connection.crossOrigin="anonymous";
          document.head.append(connection);
        }
      },450);
    }
    control.addEventListener("focus",schedule);
    control.addEventListener("pointerenter",e=>{if (e.pointerType==="mouse") schedule();});
    for (const event of ["blur","pointerleave"]) control.addEventListener(event,()=>clearTimeout(warmTimer));
  }
  function loadHls() {
    if (!libraryPromise) libraryPromise=new Promise((resolve,reject)=>{
      const script=document.createElement("script");
      // The full build handles separate HLS audio groups and track switching.
      script.src="https://cdn.jsdelivr.net/npm/hls.js@1.7.5/dist/hls.min.js";
      script.integrity="sha384-OYXwUsBNRex9vwWB4Qxhv5BJQXmysScivKT6Q/AC3xiCOcczxtUcVMrTZ4DbM7M2";
      script.crossOrigin="anonymous";
      script.onload=()=>resolve(window.Hls);
      script.onerror=()=>{ libraryPromise=null; reject(new Error("Could not load the browser player.")); };
      document.head.append(script);
    });
    return libraryPromise;
  }

  // No playback addresses in localStorage. Old failures expire faster than
  // successes so temporarily unavailable routes can return to rotation.
  function tuningKey(value) {
    let key=0;
    for (const c of value) key=Math.imul(31,key)+c.charCodeAt(0)|0;
    return `${navigator.connection?.type || navigator.connection?.effectiveType || "default"}:${key}`;
  }
  function record(stream,ok,ms,reduced=false) {
    const history=watch.read("tuning",{}),key=tuningKey(stream.url);
    delete history[key];
    history[key]={ok,ms:Math.round(ms),at:Date.now(),reduced,host:tuningKey(new URL(stream.url).hostname)};
    watch.store("tuning",Object.fromEntries(Object.entries(history).slice(-300)));
  }
  const hasAudio=(stream,audio)=>!!audio && !!stream.audio?.some(tag=>
    searchTools.language(tag).toLowerCase()===audio.toLowerCase());
  function rank(streams,manual,id,audio) {
    const history=watch.read("tuning",{}),now=Date.now();
    const tested=watch.testedRoutes(id);
    // Two distinct failed URLs on one host are evidence of a local outage.
    // A success on that host clears the penalty, even for other channels.
    const failures=new Map();
    for (const {host,ok,at} of Object.values(history)) {
      if (host && now-at<600000) failures.set(host,ok ? 0 : (failures.get(host)||0)+1);
    }
    return streams.map((stream,index)=>{
      const h=history[tuningKey(stream.url)];
      const position=tested.indexOf(index);
      let cost=position<0 ? 10000 : 9100+position;
      if (h?.ok && now-h.at<7*86400000) cost=Math.min(9000,h.ms);
      if (h && !h.ok && now-h.at<600000) cost=20000;
      if (failures.get(tuningKey(new URL(stream.url).hostname))>=2) cost+=11000;
      const reduced=manual===null && h?.ok && h.reduced && now-h.at<600000;
      const matchesAudio=hasAudio(stream,audio);
      if (matchesAudio) cost-=40000;
      if (position>=0 && watch.checkedLanguages(id).length>1) cost-=35000;
      return {stream,index,cost:index===manual?-Infinity:cost,reduced,tested:position>=0,matchesAudio};
    }).sort((a,b)=>a.cost-b.cost);
  }
  const ranked=(row,streams)=>rank(streams,null,row.id,watch.preferredAudio(row));
  const preferred=row=>ranked(row,row.streams)[0].stream;
  async function start(row,manual,remember,save,audio) {
    const generation=++session;
    clearTimeout(warmTimer);
    cancelPreview?.();
    const low=$("low").checked;
    const streams=native ? await native.invoke("channel_info",{local,id:row.id}) : row.streams;
    if (generation!==session) return;
    const ordered=rank(streams,manual,row.id,audio);
    // Don't switch to a differently dubbed feed during automatic recovery.
    const telugu=audio==="Telugu";
    let requireDub=!!audio && (manual===null || ordered[0].matchesAudio) &&
      (audio!==row.language || watch.checkedLanguages(row.id).length>1) && ordered.some(r=>r.matchesAudio);
    if (native) {
      const progress=new native.Channel();
      let started=performance.now();
      progress.onmessage=({message,index,state})=>{
        if (generation!==session) return;
        if (state==="opening") started=performance.now();
        if (state==="playing" || state==="opened") remember(row);
        if (streams[index] && (state==="playing" || state==="failed"))
          record(streams[index],state==="playing",performance.now()-started);
        if (message) notice(message);
      };
      const order=ordered.some(r=>r.cost!==10000) ? ordered.map(r=>r.index) : null;
      const codes=library.audio_codes?.[audio] || (telugu?["te","tel","te-IN"]:[]);
      const options={order,manual:manual!==null,low,audio,codes,requireDub,picture:$("picture").value};
      native.invoke("play",{local,id:row.id,options,progress}).catch(e=>{ if (session===generation) fail(e); });
      return;
    }
    const dialog=$("web-player"),video=dialog.querySelector("video"),status=$("playback-state");
    const audioMenu=$("audio-track");
    let preferredAudio=audio;
    let hls, timer, standby, attempt=0, cursor=0, active, closed=false, missingDub=false;
    const routes=()=>requireDub ? ordered.filter(r=>hasAudio(r.stream,preferredAudio)) : ordered.slice();
    let queue=routes();
    const stop=()=>{
      attempt++;
      clearInterval(timer);
      standby?.abort();
      standby=null;
      audioMenu.hidden=true;
      audioMenu.onchange=video.onloadedmetadata=null;
      audioMenu.replaceChildren();
      video.onplay=video.onpause=video.onplaying=video.onwaiting=video.onerror=video.onended=null;
      hls?.destroy();
      hls=null;
      video.removeAttribute("src");
      video.load();
    };
    const current=id=>!closed && attempt===id && session===generation && dialog.open;
    // Only warm spare manifests when the active stream is running out of
    // buffered media. No simultaneous video decoders or duplicate segments.
    function prepare(id) {
      if (low || standby || cursor>=queue.length || !canWarm()) return;
      const controller=standby=new AbortController();
      const timeout=setTimeout(()=>controller.abort(),1400);
      const probes=queue.slice(cursor,cursor+2).filter(r=>r.tested===queue[cursor].tested).map(async route=>{
        const response=await fetch(route.stream.url,{signal:controller.signal,referrerPolicy:"no-referrer"});
        if (!response.ok) throw new Error();
        const {value}=await response.body.getReader().read();
        if (!new TextDecoder().decode(value?.slice(0,128)).trimStart().startsWith("#EXTM3U")) throw new Error();
        return route;
      });
      Promise.any(probes).then(route=>{
        if (current(id) && !controller.signal.aborted) {
          const i=queue.indexOf(route,cursor);
          if (i>cursor) [queue[i],queue[cursor]]=[queue[cursor],queue[i]];
        }
      }).catch(()=>{}).finally(()=>{clearTimeout(timeout);controller.abort();});
    }
    function retryLow() {
      const untested=active.tested ? queue.findIndex((r,i)=>i>=cursor && !r.tested) : -1;
      queue.splice(untested<0?queue.length:untested,0,{...active,reduced:true,retry:true});
    }
    function next(failure=false,wasPlaying=false) {
      if (failure && active) {
        record(active.stream,false,0);
        // Keep startup attempts bounded. A successful low-bandwidth tune can
        // still fail later, after the listener has changed audio languages.
        if (active.tested && !active.retry && !queue.slice(cursor).some(r=>r.index===active.index)) {
          retryLow();
        } else if (active.tested && wasPlaying && cursor===queue.length && !active.reconnect) {
          queue.push({...active,reduced:true,retry:true,reconnect:true});
        }
      }
      stop();
      if (closed || !dialog.open) return;
      active=queue[cursor++];
      $("next-stream").hidden=cursor>=queue.length;
      if (!active) {
        $("retry").hidden=false;
        controls.busy(false);
        status.textContent=missingDub ? `This browser couldn't select ${preferredAudio} audio.` :
          "No stream played in this browser. Retry or open the M3U in your player.";
        return;
      }
      controls.busy(true);
      const id=attempt,stream=active.stream;
      const reduced=low || active.reduced || stream.prefer_low;
      const number=active.index+1;
      const label=`Stream ${number} of ${streams.length}${reduced?" · Low bandwidth":""}`;
      status.textContent=`Opening ${label.toLowerCase()}…`;
      let started=performance.now(),progress=started,position=-1,playing=false,blocked=false,paused=false;
      let frameTime=started,frames=0,waitingForVideo=0;
      let selectable=!requireDub || stream.audio.length===1;
      function tracks(list,index,select) {
        if (!current(id)) return;
        audioMenu.hidden=list.length<2;
        const language=track=>{
          const code=track.lang||track.language||"";
          return searchTools.language(/^(und|unknown)?$/i.test(code) ? track.name||track.label||"" : code);
        };
        if (list.length && requireDub && stream.audio.length>1)
          selectable=list.some(track=>language(track)===preferredAudio);
        if (audioMenu.hidden) return;
        const names=list.map((t,i)=>{
          const lang=searchTools.language(t.lang||t.language||"");
          const label=t.name||t.label||"";
          if ((t.lang||t.language)==="mul") return label||"Original";
          if ((t.lang||t.language)==="zxx") return label||"No commentary";
          if (lang==="fl") return "Floor";
          if (lang==="reg") return "Regional";
          return lang && !/^(und|unknown)$/i.test(t.lang||t.language) ? lang : label||`Track ${i+1}`;
        });
        audioMenu.replaceChildren(...names.map((name,i)=>new Option(
          names.indexOf(name)!==names.lastIndexOf(name) ? `${name} · ${i+1}` : name,i)));
        const match=list.findIndex((track,i)=>preferredAudio &&
          (preferredAudio==="Telugu" ? language(track)==="Telugu" :
          [names[i],track.name,track.label,language(track)].some(name=>name && name.toLowerCase()===preferredAudio.toLowerCase())));
        audioMenu.selectedIndex=match>=0 ? match : Math.max(0,index);
        if (match>=0 && match!==index) select(match);
        audioMenu.onchange=()=>{
          preferredAudio=language(list[audioMenu.selectedIndex])||names[audioMenu.selectedIndex];
          requireDub=hasAudio(stream,preferredAudio);
          // A language chosen in the player also applies to later retries.
          queue=queue.filter((r,i)=>i<cursor || !requireDub || hasAudio(r.stream,preferredAudio));
          $("next-stream").hidden=cursor>=queue.length;
          selectable=true;
          select(audioMenu.selectedIndex);
          audioMenu.blur();
        };
      }
      function failover() { if (current(id)) next(true,playing); }
      function play() {
        if (!current(id)) return;
        video.play().catch(e=>{
          if (!current(id) || e.name==="AbortError") return;
          if (e.name==="NotAllowedError") { blocked=true; controls.busy(false);status.textContent="Press Play to start"; }
          else failover();
        });
      }
      function confirm() {
        if (!selectable && preferredAudio) {
          // Some browsers expose only the first in-band TS track. An English
          // default is not a successful tune for a requested Telugu dub.
          missingDub=true;
          next();
          return;
        }
        if ((stream.height || row.language==="Telugu" || requireDub) && (!video.videoWidth || !video.videoHeight)) {
          waitingForVideo ||= performance.now();
          return;
        }
        waitingForVideo=0;
        if (!playing) {
          playing=true;
          remember(row);
          record(stream,true,performance.now()-started,!!active.reduced && !low);
        }
        status.textContent=`Live · ${label}`;
      }
      video.onplaying=()=>{
        if (!current(id)) return;
        blocked=false;
        progress=frameTime=performance.now();
        confirm();
      };
      video.onpause=()=>{ if (current(id) && video.paused && !video.ended && !video.error) paused=true; };
      video.onplay=()=>{ if (current(id)) paused=blocked=false; };
      video.onerror=video.onended=failover;
      video.onwaiting=()=>{ if (playing) prepare(id); };
      timer=setInterval(()=>{
        if (!current(id)) return;
        const now=performance.now();
        if (blocked || paused || (playing && video.paused) || document.hidden && !document.pictureInPictureElement) {
          progress=frameTime=now;
          if (waitingForVideo) waitingForVideo=now;
          return;
        }
        // Audio alone can advance currentTime indefinitely on an unusable TV feed.
        if (waitingForVideo) {
          if (video.videoWidth) { confirm();return; }
          else if (now-waitingForVideo>5000) { failover();return; }
        }
        if (video.currentTime!==position) { position=video.currentTime; progress=now; }
        const count=video.getVideoPlaybackQuality?.().totalVideoFrames;
        if (count!==frames || !count || !video.videoWidth) {frames=count; frameTime=now;}
        const ahead=video.buffered.length ? video.buffered.end(video.buffered.length-1)-position : 0;
        if (playing && (ahead<1 || now-progress>900)) prepare(id);
        if (now-progress>(cursor<queue.length ? playing?3000:6000 : 10000) || now-frameTime>8000) failover();
      },350);
      function builtIn() {
        video.onloadedmetadata=()=>{
          const list=Array.from(video.audioTracks||[]);
          tracks(list,list.findIndex(t=>t.enabled),i=>list.forEach((t,j)=>{ t.enabled=i===j; }));
        };
        video.src=stream.url; play();
      }
      // Chromium can advertise HLS while stalling on split audio/video or
      // failing to parse a live playlist. Start Telugu TV on the lightest
      // rendition and let hls.js adapt up. Safari can keep its native tracks.
      const direct=nativeHls(video);
      const regional=telugu || row.language==="Telugu";
      const needControls=reduced || (!video.audioTracks && (regional || preferredAudio || stream.audio?.length>1));
      if (direct && (!needControls || !window.MediaSource)) { builtIn();return; }
      loadHls().then(Hls=>{
        if (!current(id)) return;
        if (!Hls?.isSupported()) throw new Error("HLS not supported");
        // A single-rendition broadcast can start on a damaged GOP. A retry
        // should start one media segment closer to live, even at the same rate.
        hls=new Hls({maxBufferLength:15,backBufferLength:5,capLevelToPlayerSize:true,
          startLevel:reduced||regional||stream.audio?.length>1?0:-1,liveSyncDurationCount:active.retry?2:3});
        hls.on(Hls.Events.ERROR,(_,data)=>{
          if (!current(id) || !data.fatal) return;
          if (direct && !playing && data.type===Hls.ErrorTypes.NETWORK_ERROR && !data.response?.code) {
            hls.destroy(); hls=null;
            builtIn();
          } else failover();
        });
        hls.on(Hls.Events.AUDIO_TRACKS_UPDATED,(_,data)=>{
          if (current(id)) tracks(data.audioTracks,hls.audioTrack,i=>{ hls.audioTrack=i; });
        });
        hls.on(Hls.Events.AUDIO_TRACK_SWITCHED,(_,data)=>{
          if (current(id)) audioMenu.selectedIndex=data.id;
        });
        hls.once(Hls.Events.MANIFEST_PARSED,(_,data)=>{
          if (!current(id)) return;
          if (data.levels.length>1) {
            if (reduced) hls.currentLevel=0;
            else retryLow();
          }
          $("next-stream").hidden=cursor>=queue.length;
          play();
        });
        hls.loadSource(stream.url);
        hls.attachMedia(video);
      }).catch(e=>{
        if (!current(id)) return;
        if (direct) { hls?.destroy();hls=null;builtIn();return; }
        stop();
        $("retry").hidden=false;
        controls.busy(false);
        status.textContent=`${e.message} Use Save M3U to open in your player.`;
      });
    }
    $("web-title").textContent=row.name;
    $("open-m3u").onclick=()=>save([{...row,streams:[(active||routes()[0]).stream]}]);
    $("next-stream").onclick=()=>next();
    $("pip-mode").hidden=!document.pictureInPictureEnabled;
    $("pip-mode").onclick=()=> (document.pictureInPictureElement ? document.exitPictureInPicture() :
      video.requestPictureInPicture()).catch(()=>{status.textContent="Mini player needs a playing video.";});
    $("retry").hidden=true;
    $("retry").onclick=()=>{ $("retry").hidden=true; missingDub=false;queue=routes();cursor=0;next(); };
    const controls=openScreen(video,()=>{closed=true;stop();});
    next();
  }

  function preview(tile,row) {
    preload(tile,row);
    if (!canPreview) return;
    let leave;
    function enter() {
      if (!$("previews").checked || !canWarm()) return;
      cancelPreview?.();
      const video=element("video");
      video.muted=true;
      video.playsInline=true;
      video.referrerPolicy="no-referrer";
      let hls;
      const timer=setTimeout(async()=>{
        if (!tile.isConnected || !tile.getClientRects().length) return;
        tile.append(video);
        try {
          const streams=native ? await native.invoke("channel_info",{local,id:row.id}) : row.streams;
          const url=ranked(row,streams)[0].stream.url;
          if (!video.isConnected || (native && !url.startsWith("https://"))) { stop();return; }
          if (nativeHls(video)) video.src=url;
          else {
            const Hls=await loadHls();
            if (!video.isConnected) return;
            hls=new Hls({startLevel:0,capLevelToPlayerSize:true,maxBufferLength:5});
            hls.loadSource(url);
            hls.attachMedia(video);
          }
          await video.play();
          video.classList.add("ready");
        } catch { stop(); }
      },700);
      const expiry=setTimeout(()=>stop(),15000);
      function stop() {
        clearTimeout(timer);clearTimeout(expiry);
        if (leave!==stop) return;
        leave=null;
        hls?.destroy();video.removeAttribute("src");video.load();video.remove();
        if (cancelPreview===stop) cancelPreview=null;
      }
      leave=cancelPreview=stop;
    }
    tile.onpointerenter=e=>{ if (e.pointerType==="mouse") enter(); };
    tile.onfocus=()=>{ if (tile.matches(":focus-visible")) enter(); };
    tile.onpointerleave=tile.onblur=()=>leave?.();
  }
  document.addEventListener("visibilitychange",()=>{ if (document.hidden) cancelPreview?.(); });
  return {start,preferred,ranked,preview,preload,canPreview,stopPreview:()=>cancelPreview?.()};
})();
