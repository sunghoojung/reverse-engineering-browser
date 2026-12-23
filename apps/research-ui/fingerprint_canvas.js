// Fingerprinting's signal labels, event keys and display limits, and its Canvas
// readbacks: narrow PNG admission, replayed draw calls and the paged preview
// gallery with bounded, cancellable reads. Declarations only: loading it uses
// nothing that app.js or a later script defines.

      const fingerprintSignalLabels = new Map([
        ['canvas', 'Canvas'], ['webgl', 'WebGL'], ['web_audio', 'Web Audio'],
        ['navigator', 'Device, layout & WebGPU'], ['permissions', 'Permissions'],
        ['storage', 'Storage'], ['webrtc', 'WebRTC'], ['runtime', 'Runtime']
      ]);
      const signalEventDisplayLimit = 500;
      const nativeCanvasCaptureDisplayLimit = 24; // Readbacks per Rendering gallery page.
      const canvasPreviewReadLimit = 2;
      const canvasPreviewAxisLimit = 4096;
      const canvasPreviewPixelLimit = 4 * 1024 * 1024;
      const canvasGalleryPixelLimit = 16 * 1024 * 1024; // Mounted declared pixels, not decoder/RSS memory.
      const nativeCanvasDrawingMethods = new Set([
        'save', 'restore', 'scale', 'rotate', 'translate', 'transform',
        'setTransform', 'resetTransform', 'beginPath', 'closePath', 'moveTo',
        'lineTo', 'quadraticCurveTo', 'bezierCurveTo', 'arcTo', 'arc',
        'ellipse', 'rect', 'roundRect', 'fill', 'stroke', 'fillRect',
        'strokeRect', 'clearRect', 'drawImage', 'fillText', 'strokeText',
        'clip', 'putImageData', 'createConicGradient', 'createImageData',
        'createLinearGradient', 'createPattern', 'createRadialGradient',
        'addColorStop', 'setLineDash', 'getContext'
      ]);
      const nativeCanvasCallLimit = 128;
      const canvasDataUrlPattern = /^data:image\/[A-Za-z0-9.+-]+;base64,[A-Za-z0-9+/]+={0,2}$/;
      const canvasPngCrcTable = Uint32Array.from({length: 256}, (_, value) => {
        for (let bit = 0; bit < 8; bit++) value = (value >>> 1) ^ ((value & 1) ? 0xedb88320 : 0);
        return value >>> 0;
      });

      // Deliberately narrow PNG admission, not a decoder or a general PNG validator.
      // https://www.w3.org/TR/png-3/ sections 5 and 11. No compressed data is inflated.
      function inspectCanvasPng(content) {
        const reject = reason => ({reason: `${reason} Original evidence is unchanged.`});
        if (typeof content !== 'string' || !canvasDataUrlPattern.test(content)) {
          return reject('The retained bytes do not pass the image data URL validator.');
        }
        if (!content.startsWith('data:image/png;base64,')) return reject('Preview format is unsupported: only static PNG is admitted.');
        const encoded = content.slice('data:image/png;base64,'.length);
        const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
        if (encoded.length % 4 || (encoded.endsWith('==') && (alphabet.indexOf(encoded.at(-3)) & 15)) ||
            (encoded.endsWith('=') && !encoded.endsWith('==') && (alphabet.indexOf(encoded.at(-2)) & 3))) {
          return reject('PNG base64 encoding is not canonical.');
        }
        let bytes;
        try { bytes = atob(encoded); } catch { return reject('PNG base64 encoding is malformed.'); }
        const byte = offset => bytes.charCodeAt(offset);
        const uint32 = offset => ((byte(offset) * 0x1000000) + (byte(offset + 1) << 16) +
          (byte(offset + 2) << 8) + byte(offset + 3));
        if (bytes.slice(0, 8) !== '\x89PNG\r\n\x1a\n') return reject('PNG signature is invalid.');
        let offset = 8, chunks = 0, width = 0, height = 0, colorType = 0, idatBytes = 0, hasIdat = false;
        const ancillary = new Set();
        while (offset < bytes.length) {
          if (++chunks > 256) return reject('PNG exceeds the 256-chunk preview limit.');
          if (bytes.length - offset < 12) return reject('PNG chunk is truncated.');
          const length = uint32(offset), type = bytes.slice(offset + 4, offset + 8), data = offset + 8;
          if (length > bytes.length - offset - 12) return reject('PNG chunk length is invalid or truncated.');
          if (!/^[A-Za-z]{2}[A-Z][A-Za-z]$/.test(type)) return reject('PNG chunk type is invalid.');
          let crc = 0xffffffff;
          for (let index = offset + 4; index < data + length; index++) crc = (crc >>> 8) ^ canvasPngCrcTable[(crc ^ byte(index)) & 255];
          if (((crc ^ 0xffffffff) >>> 0) !== uint32(data + length)) return reject('PNG chunk CRC does not match.');
          if (chunks === 1 && type !== 'IHDR') return reject('PNG must begin with IHDR.');
          if (type === 'IHDR') {
            if (chunks !== 1 || length !== 13) return reject('PNG has a duplicate or malformed IHDR.');
            width = uint32(data); height = uint32(data + 4); colorType = byte(data + 9);
            if (!width || !height || width > canvasPreviewAxisLimit || height > canvasPreviewAxisLimit) {
              return reject('PNG dimensions exceed the 4096-pixel axis limit or are zero.');
            }
            if (width * height > canvasPreviewPixelLimit) return reject('PNG exceeds the 4 Mi-pixel preview limit.');
            if (byte(data + 8) !== 8 || ![2, 6].includes(colorType) || byte(data + 10) !== 0 ||
                byte(data + 11) !== 0 || byte(data + 12) !== 0) {
              return reject('PNG preview supports only non-interlaced 8-bit RGB or RGBA with standard compression and filtering.');
            }
          } else if (type === 'IDAT') {
            hasIdat = true; idatBytes += length;
          } else if (type === 'IEND') {
            if (length || !hasIdat || !idatBytes || data + 4 !== bytes.length) return reject('PNG is incomplete or has trailing data.');
            return {width, height, pixels: width * height};
          } else if (['acTL', 'fcTL', 'fdAT'].includes(type)) {
            return reject('Animated PNG previews are unsupported.');
          } else {
            // Only fixed-size sRGB, sBIT and pHYs metadata is admitted. Refusing other
            // chunks also excludes embedded compressed profiles/text and extensions.
            if (!['sRGB', 'sBIT', 'pHYs'].includes(type)) return reject(`PNG chunk ${type} is unsupported for previews.`);
            if (hasIdat || ancillary.has(type)) return reject('PNG metadata is duplicated or follows image data.');
            ancillary.add(type);
            if ((type === 'sRGB' && (length !== 1 || byte(data) > 3)) ||
                (type === 'sBIT' && (length !== (colorType === 2 ? 3 : 4) ||
                  [...bytes.slice(data, data + length)].some(value => value.charCodeAt(0) < 1 || value.charCodeAt(0) > 8))) ||
                (type === 'pHYs' && (length !== 9 || uint32(data) > 0x7fffffff ||
                  uint32(data + 4) > 0x7fffffff || byte(data + 8) > 1))) return reject('PNG metadata is malformed.');
          }
          offset = data + length + 4;
        }
        return reject('PNG is missing IEND.');
      }

      function canvasReadbackName(operation) {
        const match = /^(toDataURL|toBlob|getImageData)$/.exec(operation) ??
          /^(?:canvas|HTMLCanvasElement)\.(toDataURL|toBlob)$/.exec(operation) ??
          /^(?:canvas|CanvasRenderingContext2D|OffscreenCanvasRenderingContext2D)\.(getImageData)$/.exec(operation) ??
          /^(?:OffscreenCanvas)\.(convertToBlob)$/.exec(operation);
        return match?.[1] ?? null;
      }

      function requestSignalRoot(request) {
        if (!request || request.origin === 'sample') return null;
        const candidates = request.events ?? [];
        return candidates.find(event => event.type === 'request_started' && integerText(event, 'request_id') !== '0') ??
          candidates.find(event => event.type === 'request_initiated' && integerText(event, 'request_id') !== '0') ??
          candidates.find(event => integerText(event, 'request_id') !== '0') ?? null;
      }

      function signalEventKey(event) {
        return `S${integerText(event, 'session_id')}:P${event.process_id}:E${integerText(event, 'sequence_number')}`;
      }

      // A session holds many records of few operations, so each payload is
      // decoded once.
      const signalOperationsByPayload = new Map();
      function signalOperation(event) {
        let operation = signalOperationsByPayload.get(event.payload);
        if (operation === undefined) signalOperationsByPayload.set(event.payload, operation = decodePayload(event));
        return operation;
      }

      function signalTypeLabel(type) {
        const label = type.split('_').map(part => part === 'api' ? 'API' : part).join(' ');
        return label.charAt(0).toUpperCase() + label.slice(1);
      }

      function signalEventTime(event) {
        const element = RebEvidenceChips.timeElement(integerText(event, 'monotonic_time_ns'));
        element.classList.add('signal-event-time');
        return element;
      }

      function matchingSignalProfileFamily(event) {
        const profile = state.signalProfile;
        if (!profile || integerText(event, 'session_id') !== profile.session_id ||
            integerText(event, 'navigation_id') !== profile.navigation_id ||
            integerText(event, 'frame_id') !== profile.frame_id) return null;
        const sequence = integerValue(event, 'sequence_number');
        return profile.signals.find(signal => signal.category === event.category && [
          signal.first_event, signal.last_event
        ].some(reference => event.process_id === reference.process_id &&
          sequence === BigInt(reference.sequence_number))) ?? null;
      }

      function signalCoverageLabel() {
        if (state.signalProfileStatus === 'loading') return 'Building profile';
        if (state.signalProfileStatus === 'error') return 'Profile unavailable';
        const coverage = state.signalProfile?.coverage;
        if (!coverage) return 'No request profile';
        return coverage.retention_truncated || coverage.parent_depth_limited || coverage.count_saturated
          ? 'Partial' : 'Bounded';
      }

      function setSignalNotice(kind, message) {
        elements.signalNotice.dataset.kind = kind;
        elements.signalNotice.textContent = message;
      }

      function canvasCallLabel(call) {
        const parameters = call.arguments.map(value => typeof value === 'string'
          ? JSON.stringify(value) : String(value)).join(', ');
        return `${call.name}(${parameters})`;
      }

      function replayCanvasCalls(canvas, calls) {
        const context = canvas.getContext('2d');
        if (!context) return;
        context.clearRect(0, 0, canvas.width, canvas.height);
        calls.forEach(call => {
          try {
            if (call.property && canvasReplayProperties.has(call.name) && call.arguments.length === 1) {
              context[call.name] = call.arguments[0];
            } else if (!call.property && canvasReplayMethods.has(call.name)) {
              context[call.name](...call.arguments);
            }
          } catch {}
        });
      }

      function canvasRenderCaptures(signalEvents) {
        const canvasEvents = signalEvents.filter(event => event.category === 'canvas');
        const readbacks = canvasEvents.filter(event => canvasReadbackName(signalOperation(event)));
        if (state.sessionMode === 'demo' && state.canvasRenderCaptures.length > 0 && readbacks.length > 0) {
          return state.canvasRenderCaptures.map((capture, index) => ({
            ...capture, evidenceEvent: readbacks[Math.min(index, readbacks.length - 1)], demo: true
          }));
        }
        if (readbacks.length === 0) return [];
        const streams = new Map();
        const captures = [];
        const drawingCalls = new Map();
        const drawingCall = operation => {
          if (!drawingCalls.has(operation)) {
            const call = /^(?:canvas|HTMLCanvasElement|CanvasRenderingContext2D|OffscreenCanvasRenderingContext2D|CanvasGradient|CanvasPattern)\.([A-Za-z][A-Za-z0-9]*)$/.exec(operation);
            drawingCalls.set(operation, !call || !nativeCanvasDrawingMethods.has(call[1]) ? null
              : operation.startsWith('canvas.') ? call[1] : operation);
          }
          return drawingCalls.get(operation);
        };
        const orderedCanvasEvents = [...canvasEvents].sort((left, right) =>
          compareDecimalFields(left, right, 'session_id') || left.process_id - right.process_id ||
          compareDecimalFields(left, right, 'sequence_number'));
        orderedCanvasEvents.forEach(event => {
          const operation = signalOperation(event);
          const streamId = `${integerText(event, 'session_id')}:${event.process_id}:${integerText(event, 'frame_id')}`;
          const names = streams.get(streamId) ?? [];
          streams.set(streamId, names);
          const readback = canvasReadbackName(operation);
          if (readback) {
            // A frame's readbacks share its calls; each lists its own when drawn.
            const end = names.length, start = Math.max(0, end - nativeCanvasCallLimit);
            captures.push({
              id: `canvas#${captures.length + 1}`, context: '2D', width: null, height: null,
              readback, operationHash: null,
              get calls() { return names.slice(start, end).map(name => ({name, arguments: [], observedOnly: true})); },
              callsTruncated: start > 0,
              evidenceEvent: event, demo: false
            });
            return;
          }
          const name = drawingCall(operation);
          if (event.type === 'api_call' && name) names.push(name);
        });
        const artifacts = new Map();
        for (const artifact of state.artifacts ?? []) {
          if (artifact.kind !== 'canvas_data_url' || artifact.capture_origin !== 'canvas_to_data_url') continue;
          const creator = `${artifact.session_id}:${artifact.creator_event_id}`;
          artifacts.set(creator, [...artifacts.get(creator) ?? [], artifact]);
        }
        captures.forEach(capture => {
          const artifact = artifacts.get(`${integerText(capture.evidenceEvent, 'session_id')}:${integerText(capture.evidenceEvent, 'sequence_number')}`)?.shift();
          if (artifact) capture.artifact = artifact;
        });
        return captures.sort((left, right) =>
          compareDecimalFields(left.evidenceEvent, right.evidenceEvent, 'monotonic_time_ns')).reverse();
      }

      // The readbacks of one list of records, computed again only when the list
      // or the artifact catalog is replaced.
      function canvasCapturesOf(signalEvents) {
        if (state.sessionMode === 'demo') return canvasRenderCaptures(signalEvents);
        const held = signalDerived(signalEvents, 'canvas', () => ({}));
        if (!held.captures || held.artifacts !== state.artifacts) {
          held.artifacts = state.artifacts;
          held.captures = canvasRenderCaptures(signalEvents);
        }
        return held.captures;
      }

      function canvasGalleryVisible() {
        return !document.querySelector('#screen-signals').hidden && state.signalView === 'rendering';
      }

      function releaseCanvasPreview(artifact, reason) {
        const error = artifact.loadError;
        const owner = state.canvasPreviewOwners?.get(sourceIdentity(artifact));
        if (owner?.artifact === artifact) {
          owner.image?.removeAttribute('src');
          delete owner.image; delete owner.imageInfo; delete owner.imageError; delete owner.mounted;
        }
        releaseSourcePreview(artifact);
        if (error) artifact.loadError = error;
        // A removed catalog object may no longer be found by releaseSourcePreview.
        artifact.controller?.abort();
        for (const field of ['content', 'contentTruncated', 'loading', 'controller', 'previewUsed', 'contentVerified', 'contentLossy']) delete artifact[field];
        artifact.canvasPreviewNotice = reason;
      }

      function retireCanvasPreviews(reason = 'Preview released while the Rendering gallery is closed.') {
        for (const owner of state.canvasPreviewOwners?.values() ?? []) releaseCanvasPreview(owner.artifact, reason);
        state.canvasPreviewOwners?.clear();
        for (const artifact of state.artifacts) {
          if (artifact.kind === 'canvas_data_url') releaseCanvasPreview(artifact, reason);
        }
        // Remove src before detaching: hidden/detached gallery nodes must not own image data.
        elements.signalRenderList.querySelectorAll('img').forEach(image => image.removeAttribute('src'));
        elements.signalRenderList.replaceChildren();
        delete elements.signalRenderList.canvasRender;
      }

      function syncCanvasPreviews(captures) {
        if (!canvasGalleryVisible() || state.artifactReceiverError) {
          retireCanvasPreviews(state.artifactReceiverError
            ? 'Canvas previews released because the artifact catalog is unavailable.' : undefined);
          return;
        }
        const previous = state.canvasPreviewOwners ?? new Map();
        const owners = new Map();
        for (const capture of captures) {
          const artifact = capture.artifact;
          if (!artifact || artifact.kind !== 'canvas_data_url') continue;
          const identity = sourceIdentity(artifact);
          if (owners.has(identity)) continue;
          let reason = '';
          if (!sourceIsCurrent(artifact)) reason = 'The exact Canvas artifact identity is unavailable or ambiguous.';
          else if (!Number.isSafeInteger(artifact.byte_size) || artifact.byte_size <= 0) {
            reason = 'Canvas preview has an invalid size.';
          }
          if (reason) { releaseCanvasPreview(artifact, reason); continue; }
          // Previews of any size: only the current page owns text, so memory
          // follows the page, not the session.
          const prior = previous.get(identity);
          owners.set(identity, prior?.artifact === artifact ? prior : {artifact, identity});
          delete artifact.canvasPreviewNotice;
        }
        for (const [identity, owner] of previous) {
          if (owners.get(identity) !== owner) releaseCanvasPreview(owner.artifact,
            'Canvas preview evicted from the visible gallery. Original evidence is unchanged.');
        }
        state.canvasPreviewOwners = owners;
        for (const artifact of state.artifacts) {
          if (artifact.kind === 'canvas_data_url' && !owners.has(sourceIdentity(artifact)) &&
              (artifact.content !== undefined || artifact.loading)) releaseCanvasPreview(artifact,
            'Canvas preview evicted from the visible gallery. Original evidence is unchanged.');
        }
        pumpCanvasPreviews();
      }

      function pumpCanvasPreviews() {
        if (!canvasGalleryVisible() || state.artifactReceiverError) return;
        const reads = state.canvasPreviewReads ??= new Set();
        for (const owner of state.canvasPreviewOwners?.values() ?? []) {
          if (reads.size >= canvasPreviewReadLimit) break;
          const artifact = owner.artifact;
          if (reads.has(owner) || artifact.content !== undefined || artifact.loading || artifact.loadError) continue;
          reads.add(owner);
          // Keep the slot until the actual operation settles, even when an
          // aborted fetch ignores cancellation. Late headers are never read.
          void loadArtifactContent(artifact, {canvasOwner: owner}).finally(() => {
            reads.delete(owner);
            if (canvasGalleryVisible()) renderFingerprintActivity();
          });
        }
      }

      // A preview read has no deadline. Stop keeps its read slot until the
      // fetch settles, and the preview then waits for an explicit Retry.
      function stopCanvasPreview(identity) {
        const artifact = state.canvasPreviewOwners?.get(identity)?.artifact;
        if (!artifact?.loading) return;
        artifact.loadError = 'Preview read stopped. Original evidence is unchanged.';
        artifact.controller?.abort();
        renderFingerprintActivity();
      }

      function canvasPreviewProgress(artifact) {
        // A size never wraps between its number and unit.
        const size = bytes => formatByteSize(bytes).replace(' ', '\u00a0');
        return `Reading the retained Canvas preview · ${size(artifact.loadedBytes ?? 0)} of ${size(artifact.byte_size)}`;
      }

      function showCanvasGalleryPage(delta) {
        state.canvasGalleryPage = Math.max(0, (state.canvasGalleryPage ?? 0) + delta);
        renderFingerprintActivity();
      }

      function retryCanvasPreview(identity) {
        const owner = state.canvasPreviewOwners?.get(identity);
        if (!owner || !canvasGalleryVisible() || state.artifactReceiverError) return;
        delete owner.artifact.loadError;
        renderFingerprintActivity();
      }

      function canvasPreview(capture, label, replayLabel, capturedOutput = false) {
        const preview = document.createElement('figure');
        preview.className = 'signal-canvas-preview';
        preview.append(textElement('figcaption', '', label));
        const frame = document.createElement('div');
        frame.className = 'signal-canvas-frame';
        const artifact = capture.artifact;
        const owner = artifact && state.canvasPreviewOwners?.get(sourceIdentity(artifact));
        if (capturedOutput && owner && owner.artifact === artifact && owner.mounted && owner.imageInfo &&
            !owner.imageError && artifact.content !== undefined && !artifact.contentTruncated &&
            sourceIsCurrent(artifact) && canvasGalleryVisible() && !state.artifactReceiverError) {
          const image = document.createElement('img');
          owner.image = image;
          image.alt = replayLabel;
          image.decoding = 'async';
          image.addEventListener('error', () => {
            if (state.canvasPreviewOwners?.get(owner.identity) !== owner || owner.image !== image ||
                !canvasGalleryVisible() || !sourceIsCurrent(artifact)) return;
            image.removeAttribute('src');
            owner.imageError = 'The browser could not decode this PNG preview. Original evidence is unchanged.';
            delete owner.imageInfo; delete owner.mounted;
            renderFingerprintActivity();
          });
          // Header/structure and aggregate admission both precede the first src assignment.
          image.src = artifact.content;
          frame.append(image);
        } else if (capture.calls.length === 0 || !capture.width || !capture.height || !capture.demo) {
          frame.classList.add('unavailable');
          const explanation = capturedOutput && !state.canvasImageCaptureEnabled
            ? 'Image capture is off for this session. To retain sensitive Canvas output, start a Content session with Canvas images on, under Advanced options in New Live Session….'
            : capturedOutput && capture.artifact
              ? capture.artifact.canvasPreviewNotice || owner?.imageError || capture.previewReason || capture.artifact.loadError || (capture.artifact.loading
                ? canvasPreviewProgress(capture.artifact) : 'Canvas preview is waiting for a read slot.')
              : capture.calls.length
                ? 'Operation names were retained, but arguments were not, so a faithful local replay cannot be generated.'
                : 'This capture retained the readback call, but no supported earlier drawing operations.';
          const detail = textElement('span', '', explanation);
          frame.append(textElement('strong', '', 'Preview unavailable'), detail);
          const artifact = capture.artifact;
          if (capturedOutput && artifact && owner?.artifact === artifact && artifact.loading && !artifact.loadError &&
              !artifact.canvasPreviewNotice && !owner.imageError && !capture.previewReason) {
            // The read reports its progress here without rebuilding the gallery.
            owner.progress = detail;
            const stop = textElement('button', 'secondary-button', 'Stop');
            stop.type = 'button';
            stop.addEventListener('click', stopCanvasPreview.bind(null, owner.identity));
            frame.append(stop);
          }
          if (capturedOutput && capture.artifact?.loadError && !capture.artifact.canvasPreviewNotice) {
            const retry = textElement('button', 'secondary-button', 'Retry preview');
            retry.type = 'button';
            retry.addEventListener('click', retryCanvasPreview.bind(null, sourceIdentity(capture.artifact)));
            frame.append(retry);
          }
        } else {
          const canvas = document.createElement('canvas');
          canvas.width = capture.width;
          canvas.height = capture.height;
          canvas.setAttribute('role', 'img');
          canvas.setAttribute('aria-label', replayLabel);
          frame.append(canvas);
          requestAnimationFrame(() => replayCanvasCalls(canvas, capture.calls));
        }
        preview.append(frame);
        return preview;
      }

      function renderCanvasCapture(capture) {
        const card = document.createElement('article');
        card.className = 'signal-render-card';
        const header = document.createElement('header');
        header.className = 'signal-render-card-head';
        const title = document.createElement('div');
        title.append(
          textElement('h3', '', capture.id),
          textElement('p', '', `${capture.context}${capture.width ? ` · ${capture.width} × ${capture.height}` : ''} · ${capture.readback} · ${capture.calls.length} observed drawing ${capture.calls.length === 1 ? 'call' : 'calls'}`)
        );
        const badges = document.createElement('div');
        badges.className = 'signal-render-badges';
        badges.append(textElement('span', capture.demo ? 'demo' : 'live', capture.demo ? 'Demo replay' : 'Native event'));

        header.append(title, badges);

        const comparison = document.createElement('div');
        comparison.className = 'signal-canvas-comparison';
        comparison.append(
          canvasPreview(capture, capture.demo ? 'Demo output' : 'Captured output', `${capture.id} captured output`, true)
        );
        const replay = document.createElement('details');
        replay.className = 'signal-capture-disclosure';
        replay.dataset.captureKey = `${signalEventKey(capture.evidenceEvent)}:replay`;
        replay.append(textElement('summary', '', 'Compare with local replay'),
          canvasPreview(capture, 'Local replay', `${capture.id} local replay`));

        const body = document.createElement('div');
        body.className = 'signal-render-body';
        const calls = document.createElement('section');
        calls.className = 'signal-draw-calls';
        const callsHead = document.createElement('div');
        callsHead.className = 'signal-draw-calls-head';
        callsHead.append(
          textElement('h4', '', 'Drawing calls'),
          textElement('span', '', capture.calls.length
            ? `${capture.calls.length} ${capture.callsTruncated ? 'newest ' : ''}observed in renderer order`
            : 'None observed')
        );
        calls.append(callsHead);
        if (capture.calls.length) {
          const list = document.createElement('ol');
          capture.calls.forEach(call => {
            const item = document.createElement('li');
            item.append(textElement('code', '', canvasCallLabel(call)));
            list.append(item);
          });
          calls.append(list);
        } else {
          calls.append(textElement(
            'p', 'signal-draw-empty',
            `${capture.readback} was observed without a supported drawing operation earlier in the same renderer stream.`
          ));
        }

        const evidence = document.createElement('aside');
        evidence.className = 'signal-render-evidence';
        evidence.append(textElement('h4', '', 'Evidence'));
        const profileFamily = matchingSignalProfileFamily(capture.evidenceEvent);
        [
          ['event', signalEventKey(capture.evidenceEvent)],
          ['relationship', profileFamily?.confidence ?? 'not linked'],
          ['drawing scope', capture.demo ? 'deterministic demo' : 'same renderer stream'],
          ['readback', capture.readback],
          ['canvas artifact', capture.artifact?.artifact_id ?? 'not captured'],
          ['operation hash', capture.operationHash ?? 'not retained']
        ].forEach(([label, value]) => {
          const row = document.createElement('div');
          row.append(textElement('span', '', label), textElement('strong', '', value));
          evidence.append(row);
        });
        evidence.append(textElement(
          'p', '', capture.demo
            ? 'This demo image is generated locally from visible calls and is not production evidence.'
            : capture.artifact && sourceIsCurrent(capture.artifact)
              ? 'Sensitive Canvas output was captured locally for this session and linked to the native readback event.'
              : 'Operation metadata remains available even when sensitive Canvas image capture is off.'
        ));
        body.append(calls, evidence);
        const detail = document.createElement('details');
        detail.className = 'signal-capture-disclosure';
        detail.dataset.captureKey = `${signalEventKey(capture.evidenceEvent)}:evidence`;
        detail.append(textElement('summary', '', `Drawing calls & evidence · ${countText(capture.calls.length, 'call')}`), body);
        card.append(header, comparison, replay, detail);
        return card;
      }
