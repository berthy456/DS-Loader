/*<<<CRICUT_DEPLOY_PRELOAD>>>*/
/* Injected at the top of cricut-ele-design-space/preload.js.
 * contextIsolation is off in this app, so patching window.fetch and XMLHttpRequest
 * here covers the page's own requests. Everything observed is sent to the main-process
 * shim over ipc, which writes it to the log file. */
/* The whole block is wrapped: if anything here throws, the app's own preload still runs. */
try {
(function () {
  'use strict';

  const { ipcRenderer } = require('electron');
  window.__CRICUT_DEPLOY_PRELOAD__ = 1;

  const HOSTS = ['apis.cricut.com', 'prod-apis.cricut.com', 'production00a-apis.cricut.com'];
  const WATCH = ['/machine/', '/v6/users/getloggedinuser', '/v4/'];

  const CFG = {
    /* Rewrite isLocked to false in a machineinfo answer. */
    rewriteLocked: false,
    maxBody: 6000
  };

  function send(msg) { try { ipcRenderer.send('cricut-deploy', msg); } catch (e) { /* ignore */ } }
  function parse(raw) { try { return new URL(raw, location.href); } catch (e) { return null; } }
  function watched(u) {
    return !!u && HOSTS.indexOf(u.hostname) >= 0 && WATCH.some(function (p) { return u.pathname.indexOf(p) >= 0; });
  }
  function describe(u, status, body) {
    const text = typeof body === 'string' ? body : safeJson(body);
    send('RES ' + status + ' ' + u.pathname + (u.search || '') + ' <- ' + (text || '').slice(0, CFG.maxBody));
  }
  function safeJson(v) { try { return JSON.stringify(v); } catch (e) { return String(v); } }

  function rewrite(u, value) {
    if (!CFG.rewriteLocked || u.pathname.indexOf('machineinfo') < 0) return null;
    let body = value;
    const wasString = typeof body === 'string';
    if (wasString) { try { body = JSON.parse(body); } catch (e) { return null; } }
    if (!body || typeof body !== 'object' || body.isLocked === false) return null;
    body.isLocked = false;
    send('REWRITE isLocked -> false ' + u.pathname);
    return wasString ? JSON.stringify(body) : body;
  }

  /* Status-only rewrites: PUT /machine/v2/Machines/register/<serial> answers
     403 "Machine has been replaced." on the banned machine; the app treats that
     as fatal for the machine-set step and spins forever. Present a clean 204. */
  function rewriteStatus(u, status, method) {
    if (status !== 403) return null;
    if (!/^\/machine\/v2\/Machines\/register\//.test(u.pathname)) return null;
    return 200;
  }

  /* ---------- fetch ---------- */
  const origFetch = window.fetch;
  if (typeof origFetch === 'function') {
    window.fetch = function (input, init) {
      const raw = typeof input === 'string' ? input : (input && input.url);
      const u = parse(raw);
      if (!watched(u)) return origFetch.apply(this, arguments);
      send('REQ fetch ' + ((init && init.method) || 'GET') + ' ' + u.pathname + (u.search || ''));
      return origFetch.apply(this, arguments).then(function (res) {
        const st = rewriteStatus(u, res.status, (init && init.method) || 'GET');
        if (st !== null) {
          send('FIX status ' + res.status + ' -> ' + st + ' ' + u.pathname);
          return new Response('{}', {
            status: st,
            headers: { 'Content-Type': 'application/json' },
          });
        }
        return res.clone().text().then(function (body) {
          describe(u, res.status, body);
          const patched = rewrite(u, body);
          return patched
              ? new Response(patched, { status: res.status, headers: { 'Content-Type': 'application/json' } })
              : res;
        }, function () { return res; });
      });
    };
  }

  /* ---------- XMLHttpRequest ----------
   * The response getters are replaced at send() time, before any listener runs, so
   * a rewrite is in place whatever order the app reads the response in.
   * The status getter is overridden too: DS 9.81 registers the machine over XHR and
   * the raw 403 "Machine has been replaced." aborts the machine-set step (10.16
   * uses fetch, which the rewriteStatus path above already covers). */
  try {
    const XHR = window.XMLHttpRequest;
    const origOpen = XHR.prototype.open;
    const origSend = XHR.prototype.send;
    const descResponse = Object.getOwnPropertyDescriptor(XHR.prototype, 'response');
    const descResponseText = Object.getOwnPropertyDescriptor(XHR.prototype, 'responseText');
    const descStatus = Object.getOwnPropertyDescriptor(XHR.prototype, 'status');
    const descStatusText = Object.getOwnPropertyDescriptor(XHR.prototype, 'statusText');

    XHR.prototype.open = function (method, url) {
      this.__cd = { method: method, u: parse(url) };
      return origOpen.apply(this, arguments);
    };

    function realValue(xhr) {
      const d = descResponse && descResponse.get ? descResponse : descResponseText;
      if (!d || !d.get) return null;
      try { return d.get.call(xhr); } catch (e) { return null; }
    }
    function realStatusOf(xhr) {
      if (!descStatus || !descStatus.get) return null;
      try { return descStatus.get.call(xhr); } catch (e) { return null; }
    }
    function realStatusTextOf(xhr) {
      if (!descStatusText || !descStatusText.get) return null;
      try { return descStatusText.get.call(xhr); } catch (e) { return null; }
    }

    XHR.prototype.send = function () {
      const info = this.__cd;
      if (info && watched(info.u)) {
        const xhr = this, u = info.u;
        const method = info.method || 'GET';
        send('REQ xhr ' + method + ' ' + u.pathname + (u.search || ''));

        /* lazy status/statusText rewrite — covers any read order */
        if (descStatus && descStatus.get) {
          try {
            Object.defineProperty(xhr, 'status', {
              get: function () {
                const real = realStatusOf(xhr);
                const st = rewriteStatus(u, real, method);
                return st === null ? real : st;
              },
              configurable: true,
            });
            if (descStatusText && descStatusText.get) {
              Object.defineProperty(xhr, 'statusText', {
                get: function () {
                  const st = rewriteStatus(u, realStatusOf(xhr), method);
                  return st === null ? realStatusTextOf(xhr) : 'OK';
                },
                configurable: true,
              });
            }
          } catch (e) { send('FAIL xhr status getter ' + e.message); }
        }

        if (descResponse && descResponse.get) {
          let cached;
          const value = function () {
            if (cached !== undefined) return cached;
            const raw = realValue(xhr);
            /* a status-rewritten response gets the same clean '{}' the fetch
               path returns, so JSON clients never see "Machine has been replaced." */
            if (rewriteStatus(u, realStatusOf(xhr), method) !== null) {
              cached = '{}';
              return cached;
            }
            if (CFG.rewriteLocked) {
              const patched = rewrite(u, raw);
              cached = patched === null ? raw : patched;
            } else {
              cached = raw;
            }
            return cached;
          };
          try {
            Object.defineProperty(xhr, 'response', { get: value, configurable: true });
            if (descResponseText && descResponseText.get) {
              Object.defineProperty(xhr, 'responseText', { get: value, configurable: true });
            }
          } catch (e) { send('FAIL xhr getters ' + e.message); }
        }

        xhr.addEventListener('loadend', function () {
          const real = realStatusOf(xhr);
          const st = rewriteStatus(u, real, method);
          if (st !== null) send('FIX xhr status ' + real + ' -> ' + st + ' ' + u.pathname);
          describe(u, real === null ? xhr.status : real, realValue(xhr));
        });
        xhr.addEventListener('error', function () { send('RES 0 ' + u.pathname + ' <- xhr error'); });
        xhr.addEventListener('abort', function () { send('RES 0 ' + u.pathname + ' <- xhr abort'); });
      }
      return origSend.apply(this, arguments);
    };
  } catch (e) { send('FAIL xhr hook ' + e.message); }

  send('PRELOAD active ' + location.href);
})();
} catch (e) { /* the app's own preload must still run */ }
/*<<<CRICUT_DEPLOY_PRELOAD_END>>>*/
