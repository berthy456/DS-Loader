  /* Fast-iteration diagnostic: who closes the main windows ~15s after load?
     Tap BrowserWindow close/destroy callers + lifecycle events. */
  step('window close tap', function () {
    function tap(win) {
      const id = win.id;
      ['close', 'closed', 'render-process-gone'].forEach(function (ev) {
        win.on(ev, function (a, b) {
          let extra = '';
          if (b && b.reason) extra = ' reason=' + b.reason;
          else if (typeof a === 'string') extra = ' ' + a.slice(0, 80);
          log('WIN ' + id + ' EVENT ' + ev + extra);
        });
      });
      const oc = win.close, od = win.destroy;
      win.close = function () {
        log('WIN ' + id + ' CLOSE-CALLER ' + String(new Error().stack || '').split('\n').slice(1, 8).join(' | ').slice(0, 600));
        return oc.apply(this, arguments);
      };
      win.destroy = function () {
        log('WIN ' + id + ' DESTROY-CALLER ' + String(new Error().stack || '').split('\n').slice(1, 8).join(' | ').slice(0, 600));
        return od.apply(this, arguments);
      };
      let u = '';
      try { u = (win.webContents.getURL() || '').slice(-45); } catch (e) {}
      log('WIN ' + id + ' TAPPED ' + u);
    }
    try { electron.BrowserWindow.getAllWindows().forEach(tap); } catch (e) { log('FAIL tap ' + e.message); }
    electron.app.on('browser-window-created', function (e, win) { try { tap(win); } catch (e2) {} });
  });