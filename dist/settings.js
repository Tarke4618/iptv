"use strict";

(() => {
  const dialog=$("prefs"), menu=$("settings-menu");
  const clock=()=>{
    const now=new Date();
    $("clock").textContent=now.toLocaleDateString(undefined,{weekday:"short",month:"short",day:"numeric"})+
      "  ·  "+now.toLocaleTimeString(undefined,{hour:"numeric",minute:"2-digit"});
    $("clock").dateTime=now.toISOString();
  };
  clock();
  setInterval(clock,15000);

  function historyInfo() {
    const count=watch.recent.length;
    $("recent-count").textContent=`${count} channel${count===1?"":"s"} on this device`;
    $("clear-recent").disabled=!count;
    $("confirm-clear").hidden=true;
  }
  function select(page) {
    for (const button of menu.children) {
      const id=button.getAttribute("aria-controls");
      button.setAttribute("aria-pressed",id===page);
      $(id).hidden=id!==page;
    }
    $("settings-pages").scrollTop=0;
    historyInfo();
  }
  function open(page) {
    playback.stopPreview();
    select(page);
    dialog.showModal();
    menu.querySelector('[aria-pressed="true"]').focus();
  }
  for (const button of menu.children) button.onclick=()=>select(button.getAttribute("aria-controls"));
  $("preferences").onclick=()=>open("general");
  $("app-updates").onclick=()=>open("updates");
  $("close-settings").onclick=()=>dialog.close();
  $("refresh-now").onclick=()=>{dialog.close();load(local);};
  $("clear-recent").onclick=()=>{$("confirm-clear").hidden=false;$("cancel-clear").focus();};
  $("cancel-clear").onclick=()=>{historyInfo();$("clear-recent").focus();};
  $("do-clear").onclick=()=>{
    watch.recent.length=0;
    watch.store("recent",[]);
    historyInfo();
    $("keep-history").focus();
    if (library && (tab==="home" || $("list").value==="recent")) render();
  };
  $("shortcuts-help").textContent=native && /Android/i.test(navigator.userAgent)
    ? "Video opens in landscape. Tap the player to change audio, picture size or stream."
    : native ? "Player keys: F fullscreen, P mini-player, A audio, S subtitles, Z picture size, Esc close."
    : "Player keys: Space play or pause, F fullscreen, M mute, Z picture size, Esc close.";

  if (!native) return;
  const check=$("check-update"), install=$("install-update"), progress=$("update-progress");
  const status=$("update-status");
  $("release-site").hidden=true;
  $("app-updates").hidden=false;
  $("installed-build").textContent="Reading installed version…";
  status.textContent="";
  let info, pending, active=false, attempted=0;
  function available(release) {
    pending=release;
    for (const el of [$("preferences"),$("app-updates"),menu.lastElementChild]) el.classList.toggle("has-update",!!release);
    install.hidden=!release;
    check.classList.toggle("primary",!release);
    if (release) {
      const android=info.platform==="android";
      status.textContent=`Build ${release.build} is available (${(release.size/1048576).toFixed(1)} MB). `+
        (android?"Confirm installation in Android.":"The app will restart after installation. Finish watching first.");
      install.textContent=android?"Download & install":"Update & restart";
    }
  }
  async function checkNow() {
    if (active || !info?.supported) return;
    attempted=Date.now();
    active=check.disabled=install.disabled=true;
    status.textContent="Checking GitHub for updates…";
    try {
      const release=await native.invoke("check_update");
      const at=Date.now();
      watch.store("update-check",{at,build:info.build,release});
      available(release);
      if (!release) status.textContent="You’re up to date. Checked "+new Date(at).toLocaleString()+".";
    } catch (e) {
      status.textContent=`Update check failed. ${e}`;
    } finally {
      active=check.disabled=install.disabled=false;
    }
  }
  check.onclick=checkNow;
  install.onclick=async()=>{
    if (!pending || active) return;
    active=check.disabled=install.disabled=true;
    progress.value=0;
    progress.hidden=false;
    status.textContent="Verifying release…";
    try {
      const channel=new native.Channel();
      channel.onmessage=percent=>{
        progress.value=percent;
        status.textContent=percent<100?`Downloading update · ${percent}%`:"Verifying download…";
      };
      await native.invoke("install_update",{build:pending.build,progress:channel});
      status.textContent=info.platform==="android"
        ? "Finish in the Android installer. If prompted, allow installation from IPTV Aggregator."
        : "Update installed. Restarting…";
    } catch (e) {
      status.textContent=`Update failed. ${e}`;
    } finally {
      progress.hidden=true;
      active=check.disabled=install.disabled=false;
    }
  };
  function automatic() {
    if (document.hidden || !$("auto-update").checked || !info?.supported || Date.now()-attempted<3600000) return;
    const last=watch.read("update-check",null);
    if (last?.build!==info.build || Date.now()-last.at>=86400000 || last.at>Date.now()) checkNow();
  }
  native.invoke("app_build").then(build=>{
    info=build;
    $("installed-build").textContent=`Version ${info.version} · ${info.build?"Build "+info.build:"Development build"}`;
    if (!info.supported) {
      status.textContent="In-app updates require a supported release build.";
      return;
    }
    check.hidden=$("auto-setting").hidden=false;
    const last=watch.read("update-check",null);
    status.textContent=last?.build===info.build?"Last checked "+new Date(last.at).toLocaleString()+".":"Check for a new release.";
    if (last?.build===info.build && last.release?.build>info.build) available(last.release);
    $("auto-update").addEventListener("change",automatic);
    document.addEventListener("visibilitychange",automatic);
    setInterval(automatic,3600000);
    automatic();
  }).catch(()=>{
    $("installed-build").textContent="Version unavailable";
    status.textContent="Could not read the installed build. Reopen the app and try again.";
  });
})();
