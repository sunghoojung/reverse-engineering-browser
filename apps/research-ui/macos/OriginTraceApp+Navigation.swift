import Cocoa
import WebKit

// The window's navigation delegate. Each navigation tells the close guard,
// HAR save, agent bridge and session panel; a stopped web content
// process reloads once; and a finished load opens a waiting live workspace or
// runs the packaged app smoke checks (REB_APP_SMOKE_TEST).

extension OriginTraceApp {
  func webView(_ webView: WKWebView, didStartProvisionalNavigation navigation: WKNavigation!) {
    closeGuard?.navigationWillStart()
    harSave?.navigationWillStart()
    agentBridge?.navigationWillStart()
    sessionPanel?.navigationWillStart()
  }

  func webView(
    _ webView: WKWebView, decidePolicyFor navigationAction: WKNavigationAction,
    decisionHandler: @escaping (WKNavigationActionPolicy) -> Void
  ) {
    if navigationAction.targetFrame?.isMainFrame == true {
      closeGuard?.navigationWillStart()
      harSave?.navigationWillStart()
      agentBridge?.navigationWillStart()
      sessionPanel?.navigationWillStart()
    }
    decisionHandler(.allow)
  }

  // The page, and any unsaved work in it, is gone. Reload it once; a page that
  // stops again within 30 seconds of that reload is asked about, so a
  // document that cannot stay up never reloads in a loop.
  func webViewWebContentProcessDidTerminate(_ webView: WKWebView) {
    closeGuard?.navigationWillStart()
    harSave?.navigationWillStart()
    agentBridge?.navigationWillStart()
    sessionPanel?.navigationWillStart()
    // WebKit can forget the page's URL once this callback returns.
    let url = webView.url
    if let last = lastContentProcessReload, Date().timeIntervalSince(last) < 30 {
      // Outside this WebKit callback, which must not run a modal dialog.
      RunLoop.main.perform(inModes: [.default]) { [weak self] in self?.askToReloadAfterRepeatedStop(url) }
    } else {
      reloadAfterContentProcessStop(url)
    }
  }

  // The page that stopped, again with its native capability marker; neither
  // that nor the offline fallback widens what the close guard trusts.
  private func reloadAfterContentProcessStop(_ url: URL?) {
    lastContentProcessReload = Date()
    let page = url.flatMap { $0.scheme == "reb" ? $0 : nativeUIURL($0.absoluteString) }
    if let page, !isEndedLiveWorkspace(url) {
      webView?.load(URLRequest(url: page))
    } else if let localApplicationURL {
      load(localApplicationURL)
    }
  }

  private func askToReloadAfterRepeatedStop(_ url: URL?) {
    guard NSApp.isRunning, window?.isVisible == true else { return }
    let alert = NSAlert()
    alert.alertStyle = .warning
    alert.messageText = "The workspace stopped again"
    alert.informativeText =
      "Its page stopped within 30 seconds of being reloaded, and unsaved edits in it were lost. "
      + "Reload it once more, or leave the window empty."
    alert.addButton(withTitle: "Reload")
    alert.addButton(withTitle: "Not Now")
    guard alert.runModal() == .alertFirstButtonReturn else { return }
    reloadAfterContentProcessStop(url)
  }

  func webView(
    _ webView: WKWebView,
    didFailProvisionalNavigation navigation: WKNavigation!,
    withError error: Error
  ) {
    let navigationError = error as NSError
    if navigationError.domain == NSURLErrorDomain
      && navigationError.code == NSURLErrorCancelled
    {
      return
    }
    presentFatalError(error.localizedDescription)
  }

  func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
    harSave?.navigationDidFinish(webView)
    agentBridge?.navigationDidFinish(webView)
    sessionPanel?.navigationDidFinish(webView)
    if openLiveWorkspaceWhenLoaded {
      openLiveWorkspaceWhenLoaded = false
      openLiveWorkspace(nil)
    }
    guard smokeTest else { return }
    if ProcessInfo.processInfo.environment["REB_APP_SMOKE_HAR_SAVE"] == "1",
      let window, let harSave
    {
      if let harSaveSmoke {
        harSaveSmoke.didFinishNavigation()
      } else {
        let smoke = HarSaveSmoke(webView: webView, window: window, exporter: harSave)
        harSaveSmoke = smoke
        smoke.start()
      }
      return
    }
    if let scenario = ProcessInfo.processInfo.environment["REB_APP_SMOKE_NATIVE_CLOSE"],
      let window, let closeGuard
    {
      guard closeSmoke == nil else { return }
      let smoke = NativeCloseGuardSmoke(
        scenario: scenario, window: window, webView: webView, closeGuard: closeGuard
      )
      closeSmoke = smoke
      smoke.start()
      return
    }
    DispatchQueue.main.asyncAfter(deadline: .now() + 1.0) {
      let exerciseCollectionWrite =
        ProcessInfo.processInfo.environment["REB_APP_SMOKE_API_COLLECTION_WRITE"] == "1"
      let exerciseAnalystWrite =
        ProcessInfo.processInfo.environment["REB_APP_SMOKE_LOCAL_ANALYST_WRITE"] == "1"
      let exercise = """
        window.__rebSmokeExerciseError = null;
        window.__rebSmokeAnalyst = null;
        window.__rebSmokeDecoder = null;
        window.__rebSmokeDeobfuscation = null;
        return (async () => {
          const assets = ['index.html', ...[...document.querySelectorAll('script[src], link[rel="stylesheet"]')]
            .map(node => node.getAttribute('src') ?? node.getAttribute('href'))];
          for (const asset of assets) {
            const response = await fetch('/' + asset);
            if (!response.ok || !(await response.text()).length) throw new Error(`Packaged asset failed: ${asset}`);
          }
          window.__rebSmokeAssets = assets.length;
          const harBridge = window.webkit?.messageHandlers?.rebRequestExport;
          if (typeof harBridge?.postMessage !== 'function') throw new Error('Native HAR save bridge missing');
          // A destination is no export_requests_har parameter, so this is never a save.
          const badSave = {format:'reb-request-har-save-v1',query:'path=/tmp/unapproved.har',filename:'requests.har'};
          let refusedSave = false;
          try { await harBridge.postMessage(badSave); }
          catch (error) { refusedSave = String(error).includes('Invalid HAR save request'); }
          if (!refusedSave) throw new Error('Native HAR save bridge accepted an invalid request');
          const harFrame = document.createElement('iframe');
          harFrame.src = 'about:blank';
          await new Promise(resolve => {harFrame.addEventListener('load',resolve,{once:true});document.body.append(harFrame);});
          let refusedFrame = false;
          try { await harFrame.contentWindow.webkit.messageHandlers.rebRequestExport.postMessage(badSave); }
          catch (error) { refusedFrame = String(error).includes('owned application document'); }
          harFrame.remove();
          if (!refusedFrame) throw new Error('Native HAR save bridge did not enforce main-frame ownership');
          window.__rebSmokeHarSave = {available:true,invalidPayloadRefused:true,subframeRefused:true};
          for (const privatePath of ['analyst_runner_core.js', 'analyst_runner_node.js',
            'run-live-session.sh', 'OriginTrace.icns', 'research-ui/app.js']) {
            if ((await fetch('/' + privatePath)).status !== 404) throw new Error(`Private asset exposed: ${privatePath}`);
          }
          window.__rebSmokePrivateAssetsBlocked = true;
          // The backend answers these in either window: a 400 names the missing selection, a 404 would mean nobody was asked.
          for (const route of ['/api/xrefs', '/api/flow-graph']) {
            const refused = await fetch(route), body = await refused.json();
            if (refused.status !== 400 || body.code !== 'invalid_request') throw new Error(`${route} did not reach a backend: ${refused.status}`);
          }
          if (typeof mountFloat32Inspector !== 'function' || typeof createFloat32Controller !== 'function' ||
              typeof float32Panel?.controller?.run !== 'function' || typeof float32Panel.controller.snapshot !== 'function') {
            throw new Error('Packaged Float32 module/controller did not load');
          }
          // Both windows ask a backend: the live page its own, the stored one the bundled backend over reb://.
          const float32Disabled = document.querySelector('#float32-run').disabled;
          if (float32Disabled || float32Unavailable(location.protocol)) throw new Error('Packaged Float32 backend availability is incorrect');
          await float32Panel.controller.run({protocol_version:1,
            input:{representation:'float32-le',channels:1,frames:1,source:{kind:'bits',words:['80000000']}},
            reference:{representation:'float32-le',channels:1,frames:1,source:{kind:'bits',words:['00000000']}},
            tolerances:{absolute:0,relative:0,ulps:0},detail:{start:0,limit:1}});
          const completed = float32Panel.controller.snapshot();
          if (completed.pending || completed.status !== 'ready' || completed.stale) throw new Error('Packaged Float32 operation did not complete');
          const report=completed.report,row=report.detail.rows[0],comparison=report.comparison;
          const float32Output={profile:report.profile,input_sha256:report.input.sha256,reference_sha256:report.reference.sha256,
            input_bits:row.input.bits,reference_bits:row.reference.bits,input_sign_bit:row.input.sign_bit,reference_sign_bit:row.reference.sign_bit,
            input_class:row.input.class,reference_class:row.reference.class,raw_bytes_equal:comparison.raw_bytes_equal,
            all_bits_equal:comparison.all_bits_equal,all_numeric_equal:comparison.all_numeric_equal,
            all_within_tolerance:comparison.all_within_tolerance,finite_pairs:comparison.finite_pairs,
            excluded_nonfinite_pairs:comparison.excluded_nonfinite_pairs,absolute_delta:row.difference.absolute_delta,
            relative_delta:row.difference.relative_delta,ulp_distance:row.difference.ulp_distance,rms_delta:comparison.rms_delta};
          window.__rebSmokeFloat32={module_ready:true,mode:location.protocol==='http:'?'live_http':'stored_native',run_disabled:float32Disabled,output:float32Output};
          const artifacts = await fetch('/api/artifacts?limit=500').then(response => response.json());
          const source = artifacts.artifacts?.find(artifact => artifact.kind === 'javascript');
          if (source) {
            const response = await fetch(`/api/deobfuscation?artifact_id=${encodeURIComponent(source.artifact_id)}&mode=derived`);
            const analysis = await response.json();
            if (!response.ok || analysis.engine !== 'rust-oxc' || analysis.representation?.offset_unit !== 'utf-8-byte') {
              throw new Error('Packaged deobfuscation endpoint failed');
            }
            window.__rebSmokeDeobfuscation = analysis;
          }
          const wasm = artifacts.artifacts?.find(artifact => artifact.kind === 'wasm');
          if (wasm) {
            const response = await fetch(`/api/wasm?artifact_id=${encodeURIComponent(wasm.artifact_id)}`);
            const inspection = await response.json();
            if (!response.ok || !isWasmInspection(inspection, wasm)) throw new Error('Packaged WASM inspection failed');
            window.__rebSmokeWasm = inspection;
          }
          const decoder = await fetch('/api/decoder', {cache: 'no-store'}).then(response => {
            if (!response.ok) throw new Error(`Decoder GET returned ${response.status}`);
            return response.json();
          });
          if (!isDecoderEngine(decoder) || !decoder.available) {
            throw new Error('Packaged decoder contract or executable is unavailable');
          }
          const transformRequest = {protocol_version: 1, action: 'transform', operation_id: 1,
            operation: 'base64-decode', input_base64: 'U0dWc2JHOD0='};
          const transformResponse = await fetch('/api/decoder/actions', {
            method: 'POST', cache: 'no-store', headers: {'Content-Type': 'application/json'},
            body: JSON.stringify(transformRequest)
          });
          if (!transformResponse.ok) throw new Error(`Decoder transform returned ${transformResponse.status}`);
          const transform = await transformResponse.json();
          if (!isDecoderTransform(transform, transformRequest) || transform.utf8_text !== 'Hello') {
            throw new Error('Packaged decoder transform result is invalid');
          }
          const verificationResponse = await fetch('/api/decoder/actions', {
            method: 'POST', cache: 'no-store', headers: {'Content-Type': 'application/json'},
            body: JSON.stringify({protocol_version: 1, action: 'jwt_verify',
              token: 'eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjMiLCJhZG1pbiI6dHJ1ZX0.4EgcHtcYc2TlAm54RQRAMM4--ALPIGwXRwjRBu6AMoQ',
              secret: 'secret'})
          });
          if (!verificationResponse.ok) {
            throw new Error(`Decoder JWT verification returned ${verificationResponse.status}`);
          }
          const verification = await verificationResponse.json();
          if (!isJwtInspection(verification) || verification.signature_status !== 'verified') {
            throw new Error('Packaged decoder JWT verification result is invalid');
          }
          window.__rebSmokeDecoder = {decoder, transform, verification};
          if (\(exerciseCollectionWrite ? "true" : "false")) {
            const current = await fetch('/api/api-collection', {cache: 'no-store'}).then(response => {
              if (!response.ok) throw new Error(`Collection GET returned ${response.status}`);
              return response.json();
            });
            const folders = current.folders.map(folder => folder.id !== 1 ? folder : ({
              ...folder,
              variables: [...folder.variables.filter(variable => variable.name !== 'native_smoke'),
                {name: 'native_smoke', value: 'verified'}]
            }));
            const requests = current.requests.map(({created_at_ms, updated_at_ms, ...request}) => request);
            const response = await fetch('/api/api-collection/actions', {
              method: 'POST', cache: 'no-store', headers: {'Content-Type': 'application/json'},
              body: JSON.stringify({action: 'replace_api_collection',
                expected_generation: current.generation, folders, requests})
            });
            if (!response.ok) throw new Error(`Collection POST returned ${response.status}`);
            const updated = await response.json();
            if (!isApiCollection(updated)) throw new Error('Collection POST returned a malformed document');
            state.apiCollection = updated;
            state.apiCollectionLoaded = true;
            state.apiCollectionEtag = response.headers.get('ETag');
            setCollectionNotice('ready', 'Native API Collection write verified.');
            renderApiCollection();
          }
          if (\(exerciseAnalystWrite ? "true" : "false")) {
            const current = await fetch('/api/local-analyst', {cache: 'no-store'}).then(response => {
              if (!response.ok) throw new Error(`Analyst GET returned ${response.status}`);
              return response.json();
            });
            if (!isLocalAnalystWorkspace(current)) throw new Error('Analyst GET returned a malformed workspace');
            const source = 'console.info("native smoke", WB.Node.Evidence.events().length); return {seed: Utils.getVar("seed")};';
            const retained = current.files.filter(file => file.name !== '__native-smoke.js');
            const scriptID = current.files.find(file => file.name === '__native-smoke.js')?.id
              ?? current.files.reduce((maximum, file) => Math.max(maximum, file.id), 0) + 1;
            const files = [...retained.map(({content_bytes, created_at_ms, updated_at_ms, ...file}) => file), {
              id: scriptID, folder_id: 1, name: '__native-smoke.js', kind: 'analyst-script',
              language: 'javascript', content: source
            }];
            const replacement = await fetch('/api/local-analyst/actions', {
              method: 'POST', cache: 'no-store', headers: {'Content-Type': 'application/json'},
              body: JSON.stringify({action: 'replace_local_analyst_workspace',
                expected_generation: current.generation, folders: current.folders, files})
            });
            if (!replacement.ok) throw new Error(`Analyst POST returned ${replacement.status}`);
            const updated = await replacement.json();
            if (!isLocalAnalystWorkspace(updated)) throw new Error('Analyst POST returned a malformed workspace');
            const run = {
              action: 'run_local_analyst_script', protocol_version: 2, run_id: 1, script_id: scriptID,
              library_generation: updated.generation, source, variables: {seed: 'native-verified'},
              evidence: {events: [{sequence_number: '1'}], artifacts: [], trace_edges: [],
                signal_profiles: [], vm_analysis: null, selected_artifact: null,
                summary: {events: 1}},
              confirmed: true, confirmed_sensitive: false
            };
            const runResponse = await fetch('/api/local-analyst/actions', {
              method: 'POST', cache: 'no-store', headers: {'Content-Type': 'application/json'},
              body: JSON.stringify(run)
            });
            if (!runResponse.ok) throw new Error(`Analyst run returned ${runResponse.status}`);
            const result = await runResponse.json();
            if (!isLocalAnalystResult(result, run) || !result.ok) {
              throw new Error('Analyst runner returned an invalid result');
            }
            state.localAnalyst = updated;
            state.localAnalystLoaded = true;
            state.localAnalystEtag = replacement.headers.get('ETag');
            window.__rebSmokeAnalyst = {workspace: updated, result};
            renderLocalAnalyst();
          }
        [...document.querySelectorAll('.request-row')]
          .find(row => row.textContent.includes('live'))?.click();
        document.querySelector('#trace-origin')?.click();
        showScreen('vm');
        window.__rebSmokeNativeWorkspace = {
          visible: document.querySelector('#screen-vm')?.hidden === false,
          nativeConsolePresent: Boolean(document.querySelector('#native-console-panel')),
          exportPresent: Boolean(document.querySelector('#captured-export-dialog')),
          retiredDebuggerAbsent: !document.querySelector('#screen-experiments') &&
            typeof setExperimentMode === 'undefined' && typeof runDebuggerAction === 'undefined'
        };
        return true;
        })().catch(error => { window.__rebSmokeExerciseError = String(error); return false; });
        """
      webView.callAsyncJavaScript(exercise, arguments: [:], in: nil, in: .page) { result in
        if case .failure(let exerciseError) = result {
          print("SMOKE_ERROR \(exerciseError.localizedDescription)")
          NSApp.terminate(nil)
          return
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 1.0) {
          let inspection = """
            JSON.stringify({
              title: document.title,
              location: location.href,
              captureMode: state.sessionMode,
              packageAssetCount: window.__rebSmokeAssets,
              packagePrivateAssetsBlocked: window.__rebSmokePrivateAssetsBlocked === true,
              nativeHarSave: window.__rebSmokeHarSave,
              float32: window.__rebSmokeFloat32,
              stylesLoaded: [...document.styleSheets].some(sheet => sheet.href?.endsWith('/app.css')),
              nativeShell: document.documentElement.classList.contains('native-shell'),
              requests: document.querySelectorAll('.request-row').length,
              fields: document.querySelectorAll('.field-row').length,
              artifacts: document.querySelectorAll('.source-tree-row[data-artifact-id]').length,
              sourceLines: document.querySelectorAll('.source-line').length,
              broker: document.querySelector('#broker-status .ev-chip-text')?.textContent,
              retiredLiveControlsAbsent: !Object.hasOwn(state, 'debuggerSession') &&
                !document.querySelector('#websocket-inspector, #runtime-hook-traffic, #request-memory-pivot'),
              nativeWorkspace: window.__rebSmokeNativeWorkspace,
              apiCollectionContractValid: isApiCollection(state.apiCollection),
              apiCollectionGeneration: state.apiCollection?.generation,
              apiCollectionStoreVisible: document.querySelector('#collection-generation')?.textContent,
              apiCollectionWriteExercised: \(exerciseCollectionWrite ? "true" : "false"),
              localAnalystContractValid: isLocalAnalystWorkspace(state.localAnalyst),
              localAnalystGeneration: state.localAnalyst?.generation,
              localAnalystRunnerAvailable: state.localAnalystRunner?.available === true,
              localAnalystWriteExercised: \(exerciseAnalystWrite ? "true" : "false"),
              localAnalystRunOutcome: window.__rebSmokeAnalyst?.result?.outcome ?? null,
              localAnalystRunResult: window.__rebSmokeAnalyst?.result?.result_text ?? null,
              decoderContractValid: isDecoderEngine(window.__rebSmokeDecoder?.decoder),
              decoderAvailable: window.__rebSmokeDecoder?.decoder?.available === true,
              decoderTransformText: window.__rebSmokeDecoder?.transform?.utf8_text ?? null,
              decoderSignatureStatus: window.__rebSmokeDecoder?.verification?.signature_status ?? null,
              nativeWasmStatus: window.__rebSmokeWasm?.status ?? null,
              nativeWasmInstructions: window.__rebSmokeWasm?.instructions ?? null,
              nativeDeobfuscationEngine: window.__rebSmokeDeobfuscation?.engine ?? null,
              nativeDeobfuscationText: window.__rebSmokeDeobfuscation?.representation?.text ?? null,
              smokeExerciseError: window.__rebSmokeExerciseError,
              traceEnabled: !document.querySelector('#trace-origin')?.disabled,
              traceSteps: document.querySelectorAll('#backtrace-steps .trace-step').length,
              traceCoverage: document.querySelector('#coverage-value')?.textContent,
              traceReachedCanvas: [...document.querySelectorAll('.step-title')]
                .some(step => step.textContent === 'canvas · api_call'),
              viewport: [window.innerWidth, window.innerHeight, window.devicePixelRatio],
              trafficColumns: getComputedStyle(document.querySelector('.traffic-grid')).gridTemplateColumns
            })
            """
          webView.evaluateJavaScript(inspection) { result, error in
            if let error {
              print("SMOKE_ERROR \(error.localizedDescription)")
            } else {
              print("SMOKE_OK \(result ?? "no result")")
            }
            NSApp.terminate(nil)
          }
        }
      }
    }
  }
}
