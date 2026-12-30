/*<<<CRICUT_DEPLOY_SHIM>>>*/
/* ================= CRICUT DEPLOY SHIM =================
 * Injected at the top of cricut-ele-design-space/main.js.
 * Runs before any of the app's own code.
 *
 * Scope: the machine endpoints. Everything else is passed through untouched, so
 * login and the normal API keep working against the real server.
 * ===================================================== */
/* The whole block is wrapped: if anything here throws, main.js still runs. */
try {
(function () {
  'use strict';

  const SHIM_VERSION = '11.11';

  const electron = require('electron');
  const fs = require('fs');
  const os = require('os');
  const path = require('path');
  const https = require('https');
  const http = require('http');

  const DIR = path.join(os.homedir(), '.cricut-design-space');
  const LOG = path.join(DIR, 'Logs', 'cricut-deploy.log');
  const KEYS = path.join(DIR, 'cricut-deploy-keys.json');
  const BODIES = path.join(DIR, 'Logs', 'cricut-deploy-bodies');

  const CFG = {
    /* API hosts to observe. Requests to any other host are not touched. */
    hosts: ['apis.cricut.com', 'prod-apis.cricut.com', 'production00a-apis.cricut.com'],
    /* Paths whose response body is read and logged. */
    watch: ['/machine/', '/v6/users/getloggedinuser'],
    /* Answer settings/<machineTypeId> from the recorded key instead of the API. */
    serveKeys: false,
    /* Rewrite isLocked to false in a machineinfo answer. */
    forceUnlocked: false,
    /* protocol.handle('https'): registers cleanly only on a partition session, and it
       takes over every https request there. Off until the observation is proven stable. */
    intercept: false,
    /* A webRequest listener over the whole url space blocks every request until our
       callback runs. Off. */
    webRequest: false,
    maxLog: 6 * 1024 * 1024
  };

  const seen = new Set();
  function log(msg) {
    const line = new Date().toISOString() + ' ' + msg;
    try {
      fs.mkdirSync(path.dirname(LOG), { recursive: true });
      if (safeSize(LOG) > CFG.maxLog) fs.truncateSync(LOG, 0);
      fs.appendFileSync(LOG, line + '\n');
    } catch (e) { /* never break the app */ }
  }
  function logOnce(msg) {
    if (seen.has(msg)) return;
    seen.add(msg);
    log(msg);
  }
  function safeSize(f) { try { return fs.statSync(f).size; } catch (e) { return 0; } }
  function step(name, fn) {
    try {
      fn();
      log('ok: ' + name);
    } catch (e) {
      log('FAIL: ' + name + ' -> ' + (e && e.message));
    }
  }
  function urlOf(raw) {
    try { return new URL(raw); } catch (e) { return null; }
  }
  function onApiHost(u) { return CFG.hosts.indexOf(u.hostname) >= 0; }
  function watched(u) {
    return onApiHost(u) && CFG.watch.some(function (p) { return u.pathname.indexOf(p) >= 0; });
  }

  log('SHIM ' + SHIM_VERSION + ' entering, argv=' + JSON.stringify(process.argv));

  /* ---------- recorded handshake keys ---------- */
  const keys = (function () {
    try { return JSON.parse(fs.readFileSync(KEYS, 'utf8')); } catch (e) { return {}; }
  })();
  function saveKeys() {
    try { fs.writeFileSync(KEYS, JSON.stringify(keys, null, 1)); } catch (e) { log('FAIL saveKeys ' + e.message); }
  }

  function saveBody(u, status, text) {
    /* The log line is truncated so the log stays readable; the whole answer goes to its own file. */
    try {
      fs.mkdirSync(BODIES, { recursive: true });
      const name = u.pathname.replace(/[^a-zA-Z0-9]+/g, '_') + '.json';
      fs.writeFileSync(path.join(BODIES, name),
          JSON.stringify({ status: status, url: u.pathname + (u.search || ''), at: new Date().toISOString(), body: text }, null, 1));
    } catch (e) { log('FAIL saveBody ' + e.message); }
  }

  function record(u, status, text) {
    log('RES ' + status + ' ' + u.hostname + u.pathname + (u.search || ''));
    log('BODY ' + u.pathname + ' <- ' + text.slice(0, 6000));
    saveBody(u, status, text);
    const m = u.pathname.match(/\/Machines\/settings\/(-?\d+)/);
    if (!m) return;
    let body;
    try { body = JSON.parse(text); } catch (e) { return; }
    if (!body || typeof body.key !== 'string') return;
    if (keys[m[1]] && keys[m[1]].key === body.key) return;
    keys[m[1]] = { key: body.key, url: u.pathname + (u.search || ''), at: new Date().toISOString() };
    saveKeys();
    log('KEY recorded machineTypeId=' + m[1] + ' len=' + body.key.length);
  }

  function served(u) {
    if (!CFG.serveKeys) return null;
    const m = u.pathname.match(/\/Machines\/settings\/(-?\d+)/);
    if (!m || !keys[m[1]]) return null;
    logOnce('SERVE recorded key machineTypeId=' + m[1]);
    return new Response(JSON.stringify(keys[m[1]]), {
      status: 200,
      headers: { 'Content-Type': 'application/json' }
    });
  }

  function unlocked(u, text) {
    if (!CFG.forceUnlocked || u.pathname.indexOf('machineinfo') < 0) return null;
    let body;
    try { body = JSON.parse(text); } catch (e) { return null; }
    if (!body || body.isLocked === false) return null;
    body.isLocked = false;
    log('REWRITE isLocked -> false ' + u.pathname);
    return new Response(JSON.stringify(body), {
      status: 200,
      headers: { 'Content-Type': 'application/json' }
    });
  }

  /* ---------- 1. Chromium traffic: every session, https ---------- */
  function protocolHandler(request) {
    const u = urlOf(request.url);
    if (!u || !onApiHost(u)) {
      return electron.net.fetch(request, { bypassCustomProtocolHandlers: true });
    }
    if (watched(u)) log('REQ ' + (request.method || 'GET') + ' ' + u.hostname + u.pathname + (u.search || ''));

    const canned = served(u);
    if (canned) return canned;

    return electron.net.fetch(request, { bypassCustomProtocolHandlers: true }).then(function (res) {
      if (!watched(u)) return res;
      return res.clone().text().then(function (text) {
        record(u, res.status, text);
        return unlocked(u, text) || res;
      }, function () { return res; });
    }, function (e) {
      log('ERR protocol fetch ' + u.hostname + u.pathname + ' -> ' + e.message);
      throw e;
    });
  }

  function handleHttps(sess, label) {
    step('protocol.handle(https) ' + label, function () {
      sess.protocol.handle('https', protocolHandler);
    });
  }

  /* ---------- 2. webRequest observer: status even when the protocol hook is bypassed ---------- */
  const WR_EVENTS = ['onBeforeRequest', 'onBeforeSendHeaders', 'onHeadersReceived', 'onCompleted'];
  function wrapWebRequest(sess, label) {
    step('wrap webRequest ' + label, function () {
      const wr = sess.webRequest;
      for (const ev of WR_EVENTS) {
        if (typeof wr[ev] !== 'function') continue;
        const orig = wr[ev].bind(wr);
        wr[ev] = function (a, b) {
          let filters = a, listener = b;
          if (typeof a === 'function') { listener = a; filters = undefined; }
          const wrapped = function (details, cb) {
            const u = urlOf(details.url);
            if (u && watched(u)) {
              if (ev === 'onCompleted') {
                log('STATUS ' + details.statusCode + ' ' + (details.method || '?') + ' '
                    + u.pathname + ' code=' + details.code + ' detail=' + details.detail);
              } else if (ev === 'onBeforeRequest') {
                logOnce('OUT ' + (details.method || 'GET') + ' ' + u.hostname + u.pathname);
              }
            }
            if (typeof listener === 'function') return listener(details, cb);
            if (typeof cb === 'function') cb({});
          };
          return filters ? orig(filters, wrapped) : orig(wrapped);
        };
      }
      wr.onBeforeRequest({ urls: ['*://*/*'] }, function (details, cb) { cb({}); });
      wr.onCompleted({ urls: ['*://*/*'] }, function (details, cb) { cb({}); });
    });
  }

  /* ---------- 3. main-process Node traffic ---------- */
  function urlFromOptions(mod, o) {
    if (typeof o === 'string') return o;
    if (o instanceof URL) return o.href;
    if (o && (o.hostname || o.host)) {
      const proto = mod === https ? 'https' : 'http';
      const host = o.hostname || o.host;
      const port = o.port ? ':' + o.port : '';
      const p = o.path || '/';
      return proto + '://' + host + port + (p.charAt(0) === '/' ? p : '/' + p);
    }
    return '';
  }
  function observeNode(mod) {
    for (const name of ['request', 'get']) {
      const orig = mod[name];
      if (typeof orig !== 'function') continue;
      mod[name] = function () {
        const args = Array.prototype.slice.call(arguments);
        for (let i = 0; i < args.length; i++) {
          if (typeof args[i] === 'function') continue;
          const raw = urlFromOptions(mod, args[i]);
          const u = raw ? urlOf(raw) : null;
          if (u && watched(u)) log('NODE ' + name + ' ' + u.hostname + u.pathname + (u.search || ''));
          break;
        }
        return orig.apply(this, args);
      };
    }
  }

  step('node http/https observer', function () {
    observeNode(https);
    observeNode(http);
  });

  step('net.request observer', function () {
    const orig = electron.net.request;
    if (!orig) return;
    electron.net.request = function (options) {
      let raw = '';
      if (typeof options === 'string') raw = options;
      else if (options instanceof URL) raw = options.href;
      else if (options && (options.hostname || options.host)) {
        const port = options.port ? ':' + options.port : '';
        const p = options.path || '/';
        raw = 'https://' + (options.hostname || options.host) + port + (p.charAt(0) === '/' ? p : '/' + p);
      }
      const u = raw ? urlOf(raw) : null;
      if (u && watched(u)) log('NET.request ' + u.hostname + u.pathname + (u.search || ''));
      return orig.apply(this, arguments);
    };
  });

  step('net.fetch observer', function () {
    const orig = electron.net.fetch;
    if (!orig) return;
    electron.net.fetch = function (input) {
      const raw = typeof input === 'string' ? input : (input && input.url);
      const u = raw ? urlOf(raw) : null;
      if (u && watched(u)) log('NET.fetch ' + u.hostname + u.pathname + (u.search || ''));
      return orig.apply(this, arguments);
    };
  });

  /* ---------- 4. autoUpdater insurance ---------- */
  step('autoUpdater', function () {
    const au = electron.autoUpdater;
    if (!au) return;
    au.setFeedURL = function () { logOnce('BLOCK autoUpdater.setFeedURL'); };
    au.checkForUpdates = function () { logOnce('BLOCK autoUpdater.checkForUpdates'); return Promise.resolve(null); };
    au.checkForUpdatesAndNotify = function () { logOnce('BLOCK autoUpdater.checkForUpdatesAndNotify'); return Promise.resolve(null); };
    au.downloadUpdate = function () { logOnce('BLOCK autoUpdater.downloadUpdate'); };
    au.quitAndInstall = function () { logOnce('BLOCK autoUpdater.quitAndInstall'); };
  });

  /* ---------- 5. which windows exist, and which preload they really get ---------- */
  step('window dump', function () {
    let round = 0;
    const dump = function () {
      round++;
      try {
        const list = electron.BrowserWindow.getAllWindows();
        log('WINDOWS r' + round + ' n=' + list.length + ' ' + JSON.stringify(list.map(function (w) {
          const b = w.getBounds();
          return {
            id: w.id, title: w.getTitle(), url: w.webContents.getURL(),
            x: b.x, y: b.y, w: b.width, h: b.height,
            visible: w.isVisible(), destroyed: w.isDestroyed()
          };
        })));
      } catch (e) { log('FAIL window dump r' + round + ' ' + e.message); }
      try {
        log('CONTENTS r' + round + ' ' + JSON.stringify(Array.from(contentsById.entries()).map(function (e) {
          const c = e[1];
          return c.isDestroyed() ? { id: e[0], destroyed: true }
                                 : { id: e[0], url: c.getURL(), type: c.getType() };
        })));
      } catch (e) { log('FAIL contents dump r' + round + ' ' + e.message); }
      if (round < 6) setTimeout(dump, 5000);
    };
    setTimeout(dump, 4000);
  });

  step('renderer probe', function () {
    electron.app.on('web-contents-created', function (event, contents) {
      const id = contents.id;
      contents.once('dom-ready', function () {
        try {
          contents.executeJavaScript(
              "(function(){return JSON.stringify({url:location.href," +
              "preload:!!window.__CRICUT_DEPLOY_PRELOAD__," +
              "fetch:String(window.fetch).slice(0,60)})})()").then(function (r) {
            log('WC ' + id + ' ' + r);
          }, function (e) { log('FAIL wc probe ' + id + ' ' + e.message); });
        } catch (e) { log('FAIL wc probe ' + id + ' ' + e.message); }
      });
    });
  });

  /* ---------- 5b. what the app shows and remembers about the machine ----------
   * Read-only: the machine/device elements in the page, and the machine keys in
   * localStorage. This is how the "the button says Cricut, not Maker" state is read. */
  /* The visible device button is app-machine-connection-status-icon in the design-space-tabs
   * shell window; its label is toolbarText, pushed from the canvas page over ipc. */
  const MACHINE_PROBE =
    "(function(){" +
    "var out={url:location.href.slice(0,120)};" +
    "try{" +
    "var sel='[data-test-id],[data-testid],[class*=\"machine-picker\"],[class*=\"machine-connection\"],[aria-label*=\"achine\"]';" +
    "var seen=[];var all=document.querySelectorAll(sel);" +
    "for(var i=0;i<all.length&&seen.length<60;i++){" +
    "var e=all[i];" +
    "var t=(e.innerText||e.getAttribute('aria-label')||'').replace(/\\s+/g,' ').trim().slice(0,90);" +
    "var id=e.getAttribute('data-test-id')||e.getAttribute('data-testid');" +
    "var cls=String(e.className||'');" +
    "if(!t&&!id)continue;" +
    "if(!/machine|device|picker|connected/i.test((id||'')+' '+cls+' '+t))continue;" +
    "seen.push({tag:e.tagName,testid:id,cls:cls.slice(0,70),text:t});" +
    "}" +
    "out.dom=seen;" +
    "}catch(e){out.domErr=String(e);}" +
    "try{" +
    "out.ls=Object.keys(localStorage).filter(function(k){return /machine|recent|selected/i.test(k);})" +
    ".map(function(k){return k+' = '+String(localStorage.getItem(k)).slice(0,400);});" +
    "}catch(e){out.lsErr=String(e);}" +
    "return JSON.stringify(out);})()";

  /* The canvas page is a BrowserView inside the design-space-tabs shell window, so it is
   * not in BrowserWindow.getAllWindows(). Every webContents is tracked here instead. */
  const contentsById = new Map();
  step('track webContents', function () {
    electron.app.on('web-contents-created', function (event, contents) {
      contentsById.set(contents.id, contents);
      contents.on('destroyed', function () { contentsById.delete(contents.id); });
      contents.on('console-message', function (e, a, b, c, d) {
        let level, message, sourceId;
        if (a && typeof a === 'object') { level = a.level; message = a.message; sourceId = a.sourceId; }
        else { level = a; message = b; sourceId = d; }
        const num = typeof level === 'number' ? level : ({error: 3, warning: 2, info: 1, log: 1})[level] || 0;
        if (num < 2) return;
        const page = String(sourceId || '').split('/').slice(-2).join('/');
        log('CONSOLE wc' + contents.id + ' ' + page + ' ' + String(message).replace(/\s+/g, ' ').slice(0, 900));
      });
      /* tap main->renderer sends: see whether bridge frames reach the page */
      const origSend = contents.send;
      contents.send = function (channel) {
        try {
          let preview = '';
          const rest = Array.prototype.slice.call(arguments, 1);
          if (typeof channel === 'string' && /device|bridge|machine/i.test(channel)) {
            preview = 'ch=' + channel + ' ';
          }
          const a0 = rest[0];
          let s = '';
          if (typeof a0 === 'string') s = a0;
          else if (a0 && typeof a0 === 'object') { try { s = JSON.stringify(a0); } catch (e) { s = ''; } }
          if (s && /DEVICES_CONNECTED|deviceList|methodAction|bridgeError|riSingle|NO_DEVICES/i.test(s)) {
            preview += 'payload=' + s.replace(/\s+/g, ' ').slice(0, 350);
          }
          if (preview) log('SENDTO wc' + contents.id + ' ' + preview);
        } catch (e) { /* never break the app */ }
        return origSend.apply(this, arguments);
      };
    });
  });

  step('machine probe', function () {
    const run = function (round) {
      let done = false;
      for (const [id, contents] of contentsById) {
        try {
          if (contents.isDestroyed()) continue;
          const u = contents.getURL();
          if (u.indexOf('app.asar') < 0) continue;
          done = true;
          contents.executeJavaScript(MACHINE_PROBE).then(function (r) {
            log('MACHINE r' + round + ' wc' + id + ' ' + r);
          }, function (e) { log('FAIL machine probe r' + round + ' wc' + id + ' ' + e.message); });
        } catch (e) { log('FAIL machine probe r' + round + ' ' + e.message); }
      }
      if (!done) log('MACHINE r' + round + ' no app webContents yet');
      if (round < 30) setTimeout(function () { run(round + 1); }, 10000);
    };
    setTimeout(function () { run(1); }, 15000);
  });

  /* ---------- 5b. machine-connection trace ----------
   * patch-autoupdate.py --observe hooks the app's own decision points and appends
   * "key=value" lines to window.__CD.L in the canvas page. This drains the new lines
   * every 5 s into the log as CD <line>, so the connection chain is readable without a click. */
  const CD_PROBE =
    "(function(){var c=window.__CD;if(!c)return 'no __CD';" +
    "var i=c.__i||0;var n=c.L.slice(i);c.__i=c.L.length;" +
    "return n.join('\\n');})()";

  const cdReported = new Set();
  step('machine trace', function () {
    const run = function () {
      for (const [id, contents] of contentsById) {
        try {
          if (contents.isDestroyed()) continue;
          if (contents.getURL().indexOf('app.asar') < 0) continue;
          contents.executeJavaScript(CD_PROBE).then(function (r) {
            const text = String(r);
            if (text === 'no __CD') {
              if (!cdReported.has(id)) { cdReported.add(id); log('CD wc' + id + ' no __CD'); }
              return;
            }
            if (text) log('CD wc' + id + ' ' + text.slice(0, 6000));
          }, function (e) { log('FAIL machine trace wc' + id + ' ' + e.message); });
        } catch (e) { log('FAIL machine trace ' + e.message); }
      }
      setTimeout(run, 5000);
    };
    setTimeout(run, 12000);
  });

  /* ---------- 5c. command file: run a snippet in a page, log the answer ----------
   * ~/.cricut-design-space/cricut-deploy-cmd.json
   *   { "id": "any", "target": "tabs" | "canvas", "js": "<expression>" }
   * The shim reads it every 2 s, runs js in the matching page, logs the result to
   * cricut-deploy.log as CMD <id> RESULT ..., then deletes the file.
   * Used to reproduce a test without a click, so the app's own state can be read. */
  const CMD = path.join(DIR, 'cricut-deploy-cmd.json');

  step('command file', function () {
    setInterval(function () {
      let cmd;
      try {
        if (!fs.existsSync(CMD)) return;
        cmd = JSON.parse(fs.readFileSync(CMD, 'utf8'));
        fs.unlinkSync(CMD);
      } catch (e) { log('FAIL cmd read ' + e.message); return; }
      const js = String(cmd.js || '');
      if (!js) return;
      const id = String(cmd.id || '-');
      const want = String(cmd.target || 'canvas');
      let ran = false;
      for (const [cid, contents] of contentsById) {
        try {
          if (contents.isDestroyed()) continue;
          const u = contents.getURL();
          const isTabs = u.indexOf('design-space-tabs') >= 0;
          const isCanvas = u.indexOf('design-space-app') >= 0;
          if (want === 'tabs' && !isTabs) continue;
          if (want === 'canvas' && !isCanvas) continue;
          if (want === 'home' && u.indexOf('design-space-home') < 0) continue;
          if (want === 'all' && u.indexOf('app.asar') < 0) continue;
          ran = true;
          contents.executeJavaScript(js).then(function (r) {
            log('CMD ' + id + ' RESULT wc' + cid + ' ' + String(r).slice(0, 8000));
          }, function (e) { log('FAIL CMD ' + id + ' wc' + cid + ' ' + e.message); });
        } catch (e) { log('FAIL CMD ' + id + ' wc' + cid + ' ' + e.message); }
      }
      if (!ran) log('FAIL CMD ' + id + ' no page for target ' + want);
    }, 2000);
  });

  /* ---------- 6. ipc from the preload shim ---------- */
  step('ipc log channel', function () {
    /* preload-shim.js sends "RES <status> <path> <- <body>" for every watched call. */
    electron.ipcMain.on('cricut-deploy', function (event, msg) {
      const text = String(msg);
      log('RENDERER ' + text);
      const parts = text.split(' <- ');
      if (parts.length < 2) return;
      const head = parts[0].split(' ');
      if (head[0] !== 'RES') return;
      let pathname = head[2] || '', search = '';
      const q = pathname.indexOf('?');
      if (q >= 0) { search = pathname.slice(q); pathname = pathname.slice(0, q); }
      if (!pathname.match(/\/Machines\/settings\/(-?\d+)/)) return;
      record({ hostname: 'renderer', pathname: pathname, search: search }, head[1], parts[1]);
    });
  });

  /* ---------- 6b. IPC boundary observer ----------
   * The renderer reaches the bridge over ipcBridge.pluginDeviceCommonRequest; the
   * main process then writes to the plugin's stdin. This wraps every ipcMain
   * handler registration so any message carrying a bridge payload is logged with
   * its channel. If a renderer-side send never appears here, the loss is in the
   * renderer's own IPC bridge; if it appears here but not on the plugin's stdin,
   * the loss is in the plugin host. */
  step('ipc observer', function () {
    function summarize(v) {
      try {
        if (typeof v === 'string') return v;
        if (v && typeof v === 'object') {
          if (typeof v.toString === 'function' && v.length !== undefined && v.length < 4096 &&
              typeof v.readUInt8 === 'function') {
            return '<buf ' + v.length + '> ' + v.toString('hex').slice(0, 200);
          }
          return JSON.stringify(v).slice(0, 300);
        }
      } catch (e) { /* circular */ }
      return String(v);
    }
    for (const fnName of ['handle', 'on']) {
      const orig = electron.ipcMain[fnName];
      if (typeof orig !== 'function') continue;
      electron.ipcMain[fnName] = function (channel) {
        const args = Array.prototype.slice.call(arguments);
        const handler = args[1];
        if (typeof handler === 'function') {
          args[1] = function (event) {
            try {
              for (let i = 1; i < arguments.length; i++) {
                const s = summarize(arguments[i]);
                if (s && (s.indexOf('methodAction') >= 0 || s.indexOf('authData') >= 0 ||
                          s.indexOf('DEVICE') >= 0 || s.indexOf('pluginDeviceCommon') >= 0)) {
                  log('IPC ' + fnName + ' ch=' + String(channel).slice(0, 70) + ' ' + s.slice(0, 320));
                }
              }
            } catch (e) { /* never break the app */ }
            return handler.apply(null, arguments);
          };
        }
        return orig.apply(electron.ipcMain, args);
      };
    }
  });

  /* ---------- 6c. Bridge probe ----------
   * The device-common bridge opens its own ping interaction at startup; while that
   * interaction is open it refuses every request with kInvalidStartInteractionStatus
   * (bridgeError -55 on the wire, status 6 on enumeration). The app only ever sends
   * methodAction 37/38/41; replay the handshake messages it never sends, once, a few
   * seconds after the bridge starts, and log what comes back. CLOSE_MA (17) and
   * riCloseInteraction (3) are deliberately omitted: the 10.1 baseline comment says
   * injecting them mid-handshake re-stuck the plugin at riPing. */
  step('bridge probe', function () {
    const PROBES = [
      { status: 5 },        /* riPingReply - closes the ping interaction the plugin opens */
      { status: 8 },        /* riGetLogLevel */
      { methodAction: 12 }, /* STARTUP_BRIDGE_MA */
      { methodAction: 10 }, /* GET_OPEN_DEVICE_MA */
      { methodAction: 15 }, /* ENUMERATE_MA */
      { methodAction: 39 }, /* DEVICES_ENUMERATE */
      { methodAction: 37 }  /* DEVICES_ENUMERATE_START */
    ];
    let handler = null, windowId = 0, scheduled = false, ran = false;
    function brief(v) {
      try {
        if (v && typeof v === 'object') return JSON.stringify(v).slice(0, 400);
        return String(v).slice(0, 400);
      } catch (e) { return '[unserialisable]'; }
    }
    function run() {
      if (ran) return;
      if (!handler || !windowId) { log('PROBE skipped h=' + !!handler + ' w=' + windowId); return; }
      ran = true;
      PROBES.forEach(function (p, i) {
        setTimeout(function () {
          log('PROBE -> ' + JSON.stringify(p));
          try {
            const r = handler({ sender: { id: windowId } }, p);
            if (r && typeof r.then === 'function') {
              r.then(function (v) { log('PROBE reply ' + brief(v)); },
                    function (e) { log('PROBE reject ' + (e && e.message)); });
            } else {
              log('PROBE reply ' + brief(r));
            }
          } catch (e) { log('PROBE error ' + e.message); }
        }, i * 400);
      });
    }
    const origHandle = electron.ipcMain.handle;
    if (typeof origHandle !== 'function') return;
    electron.ipcMain.handle = function (channel) {
      const args = Array.prototype.slice.call(arguments);
      const h = args[1];
      if (typeof h === 'function' && channel === 'PluginDeviceCommonRequest') {
        handler = h; /* capture at registration; the probe may run before any call */
      }
      if (typeof h === 'function' && channel === 'PluginDeviceCommonStart') {
        args[1] = function (event) {
          windowId = (event && event.sender) ? event.sender.id : 0;
          log('PROBE window ' + windowId);
          if (!scheduled) { scheduled = true; setTimeout(run, 8000); }
          return h.apply(null, arguments);
        };
      }
      return origHandle.apply(electron.ipcMain, args);
    };
  });

  /* ---------- 7. Plugin stderr tap ----------
   * The CricutDevice / CricutDeviceIO helpers write their own bridge
   * diagnostics to stderr; the app discards them. Only stderr is tapped so the
   * plugin's stdout and its IPC channel stay untouched. */
  step('plugin stderr tap', function () {
    const cp = require('child_process');
    for (const fn of ['fork', 'spawn']) {
      if (typeof cp[fn] !== 'function') continue;
      const orig = cp[fn].bind(cp);
      cp[fn] = function (command) {
        const argv = Array.prototype.slice.call(arguments);
        const cmd = String(command);
        if (/plugins[\\/]/.test(cmd)) {
          /* The helpers only write their bridge.log when this is set. */
          const opts = (argv[2] && typeof argv[2] === 'object') ? argv[2] : (argv[2] = {});
          opts.env = Object.assign({}, opts.env || process.env, { ENABLE_BRIDGE_LOG_FILES: '1' });
        }
        const child = orig.apply(null, argv);
        if (!/plugins[\\/]/.test(cmd)) return child;
        const label = path.basename(cmd);
        logOnce('SPAWN ' + fn + ' ' + cmd + ' ' + JSON.stringify(Array.prototype.slice.call(argv, 1)));
        try {
          if (child.stderr) {
            child.stderr.on('data', function (d) {
              const s = d.toString().trim();
              if (s) log('PLUGIN ' + label + ' | ' + s.slice(0, 900));
            });
          }
          /* What the app actually writes to the plugin's stdin, in hex. */
          if (label === 'CricutDevice' && child.stdin && typeof child.stdin.write === 'function') {
            const write = child.stdin.write.bind(child.stdin);
            child.stdin.write = function (chunk) {
              try {
                const b = Buffer.isBuffer(chunk) ? chunk : Buffer.from(String(chunk));
                log('STDIN ' + label + ' [' + b.length + '] ' + b.toString('hex').slice(0, 400));
              } catch (e) { /* never break the app */ }
              return write.apply(null, arguments);
            };
          }
          /* The plugin's frames back to the app. A second 'data' listener does
           * not disturb the app's own reader. */
          if (label === 'CricutDevice' && child.stdout) {
            child.stdout.on('data', function (b) {
              log('STDOUT ' + label + ' [' + b.length + '] ' + b.toString('hex').slice(0, 400));
            });
          }
          child.on('exit', function (code, sig) {
            log('PLUGIN ' + label + ' exit code=' + code + ' signal=' + sig);
          });
        } catch (e) { log('FAIL stderr tap ' + label + ' -> ' + e.message); }
        return child;
      };
    }
  });

  electron.app.on('session-created', function (sess) {
    const label = 'partition:' + (sess.partition || '');
    if (CFG.webRequest) wrapWebRequest(sess, label);
    if (CFG.intercept) handleHttps(sess, label);
  });

  electron.app.whenReady().then(function () {
    if (CFG.webRequest) wrapWebRequest(electron.session.defaultSession, 'default');
    if (CFG.intercept) handleHttps(electron.session.defaultSession, 'default');
    log('keys recorded: ' + JSON.stringify(Object.keys(keys)));
  });
})();
} catch (e) { /* main.js must still run */ }
/*<<<CRICUT_DEPLOY_SHIM_END>>>*/
