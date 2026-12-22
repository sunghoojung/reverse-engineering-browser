"""The fixed list of facts the probe page reports, and how each is kept.

A fact is kept as it is when it describes the browser build. It is kept as a
keyed digest when its value could describe this machine or its owner: the
digest still says "same" or "different", and nothing else. A fact this list
does not name is kept as a digest too, so a new one never leaks by accident.

``ratio`` facts are measurements: two browsers differ only when one median is
at least that many times the other. ``lower_is_worse`` says which way is worse.
"""

from dataclasses import dataclass


@dataclass(frozen=True)
class Fact:
    about: str
    digest: bool = False
    ratio: float = 0.0
    lower_is_worse: bool = False
    may_throw: bool = False  # an error is an answer, not a failed measurement


FACTS = {
    "page.state": Fact("Visibility, secure context and HTTP version of the page load"),
    "ua.string": Fact("navigator.userAgent"),
    "ua.appVersion": Fact("navigator.appVersion"),
    "ua.hints.low": Fact("Client hints every page gets"),
    "ua.hints.high": Fact("Client hints a page asks for, macOS version excepted"),
    "ua.hints.platformVersion": Fact("The macOS version client hint", digest=True),
    "navigator.fields": Fact("The plain navigator fields, webdriver among them"),
    "navigator.languages": Fact("navigator.language and languages", digest=True),
    "navigator.hardwareConcurrency": Fact("Processor count (Brave randomises it)", digest=True),
    "navigator.deviceMemory": Fact("Memory size (Brave randomises it)", digest=True),
    "navigator.brave": Fact("navigator.brave, its members and isBrave()"),
    "navigator.plugins": Fact("Plugin and MIME type names (Brave randomises them)"),
    "navigator.pluginCount": Fact("Number of plugins"),
    "navigator.connection": Fact("navigator.connection", digest=True),
    "navigator.permissions": Fact("State of every queryable permission"),
    "navigator.mediaDevices": Fact("Media device kinds and labels", digest=True),
    "navigator.voices": Fact("Speech voices", digest=True),
    "navigator.storageQuota": Fact("Storage quota", digest=True),
    "window.chrome": Fact("Members of window.chrome"),
    "window.ethereum": Fact("Wallet provider globals"),
    "screen.values": Fact("Screen and window sizes and positions", digest=True),
    "screen.color": Fact("Color depth and pixel ratio", digest=True),
    "screen.browserUi": Fact("Window size minus page size: toolbars and info bars"),
    "screen.media": Fact("Display media queries", digest=True),
    "canvas.pixels": Fact("2D canvas pixels (Brave randomises them)", digest=True),
    "canvas.dataUrl": Fact("2D canvas as a data URL (Brave randomises it)", digest=True),
    "canvas.textMetrics": Fact("measureText of one line", digest=True),
    "webgl.identity": Fact("WebGL vendor and renderer", digest=True),
    "webgl.extensions": Fact("WebGL extensions", digest=True),
    "webgl.limits": Fact("WebGL limits", digest=True),
    "webgl.pixels": Fact("Pixels of one WebGL shader (Brave randomises them)", digest=True),
    "webgl2.identity": Fact("WebGL 2 vendor and renderer", digest=True),
    "webgl2.extensions": Fact("WebGL 2 extensions", digest=True),
    "webgl2.limits": Fact("WebGL 2 limits", digest=True),
    "webgl2.pixels": Fact("Pixels of one WebGL 2 shader (Brave randomises them)", digest=True),
    "webgpu.adapter": Fact("WebGPU features and adapter", digest=True),
    "audio.samples": Fact("Offline audio samples (Brave randomises them)", digest=True),
    "fonts.present": Fact("Which of 36 font names change text width", digest=True),
    "js.natives": Fact("Name, length, source text and own keys of 28 native functions"),
    "js.stackFormat": Fact("Error.stack text of ten kinds of error"),
    "js.stackTraceLimit": Fact("Error.stackTraceLimit and the deepest stack kept"),
    "js.stackHooks": Fact("Calls to a page's Error.prepareStackTrace no page code asked for"),
    "js.recursionDepth": Fact("Calls before a stack overflow", ratio=1.1, lower_is_worse=True),
    "js.engine": Fact("Wasm features, isolation, gc and Math results"),
    "js.locale": Fact("Locale, number format and ICU data size", digest=True),
    "js.timeZone": Fact("Time zone", digest=True),
    "surface.globals": Fact("Every property of window"),
    "surface.globalOrder": Fact("The order window lists its properties in"),
    "surface.interfaces": Fact("Every property of every interface, prototype and namespace"),
    "surface.css": Fact("Every computed style property"),
    "surface.cssSupports": Fact("Seven recent CSS features"),
    "surface.permissionsPolicy": Fact("Every permissions policy feature name"),
    "surface.allowedFeatures": Fact("Features the policy allows the page"),
    "surface.codecs": Fact("Media types played, buffered and recorded"),
    "surface.webrtcCodecs": Fact("WebRTC send codecs"),
    "surface.worker": Fact("A dedicated worker ran"),
    "worker.globals": Fact("Every property of a worker's global"),
    "worker.interfaces": Fact("Every property of every interface in a worker"),
    "worker.userAgent": Fact("navigator.userAgent in a worker"),
    "worker.languages": Fact("Languages in a worker", digest=True),
    "worker.hardwareConcurrency": Fact("Processor count in a worker", digest=True),
    "worker.stack": Fact("Error.stack in a worker"),
    "timing.granularityMicroseconds": Fact("Smallest step of performance.now()"),
    "speed.javascript": Fact("Optimized JavaScript loop, ms", ratio=1.25),
    "speed.interpreted": Fact("Compiling and first-running 1500 functions, ms", ratio=1.25),
    "speed.builtins": Fact("Sort, JSON and regular expression work, ms", ratio=1.25),
    "speed.math": Fact("A million Math.sin and Math.random calls, ms", ratio=1.25),
    "speed.intl": Fact("300 date formatters, ms", ratio=1.25),
    "speed.dom": Fact("Building and laying out 4000 elements, ms", ratio=1.25),
    "speed.navigatorReads": Fact("60000 navigator and screen reads, ms", ratio=1.25),
    "speed.canvasReadback": Fact("20 canvas.toDataURL calls, ms", ratio=1.25),
    "speed.webglParameter": Fact("200000 gl.getParameter calls, ms", ratio=1.25),
    "speed.webAssembly": Fact("Wasm loop, ms", ratio=1.25),
    "speed.fetch": Fact("One loopback fetch, ms", ratio=1.25),
    "shields.blocking": Fact("Which loopback scripts with ad-list paths Shields blocks"),
    "network.referrer": Fact("Referrer a cross-site fetch carries"),
    "media.widevine": Fact("Whether Widevine is offered", may_throw=True),
    "headers.navigation": Fact("Headers of the page load, in order"),
    "headers.script": Fact("Headers of a script, in order"),
    "headers.style": Fact("Headers of a stylesheet, in order"),
    "headers.worker": Fact("Headers of a worker script, in order"),
    "headers.fetch": Fact("Headers of fetch(), in order"),
    "headers.post": Fact("Headers of a JSON POST, in order"),
    "headers.cross-site": Fact("Headers of a cross-site fetch, in order"),
    "headers.xhr": Fact("Headers of XMLHttpRequest, in order"),
    "headers.image": Fact("Headers of an image, in order"),
    "headers.frame": Fact("Headers of a cross-site frame, in order"),
    "headers.beacon": Fact("Headers of sendBeacon, in order"),
    "headers.websocket": Fact("Headers of a WebSocket handshake, in order"),
    "headers.acceptLanguage": Fact("Accept-Language values (Brave randomises the weight)", digest=True),
    "tls.clientHello": Fact("Cipher suites, extensions, groups and ALPN of the ClientHello"),
}


def failed(name, value):
    """Whether a run has no answer for a fact, only the reason it has none."""
    if not isinstance(value, str):
        return False
    return (value in ("timed out", "undefined", "not reported")
            or value.startswith("threw ") and not rule(name).may_throw)


def rule(name):
    """The rule of a fact; a name this list does not know is kept as a digest."""
    return FACTS.get(name, Fact("Not in the fact list", digest=True))
