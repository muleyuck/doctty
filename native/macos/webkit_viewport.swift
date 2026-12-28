// Experimental renderer: a single WKWebView serves repeated viewport captures.
// Protocol: newline-delimited JSON on stdin/stdout. No production app changes.
import AppKit
import Foundation
import UniformTypeIdentifiers
import WebKit
import zlib

// Serves the page from memory and files below the read root from disk, so
// nothing is written next to the document. Pages loaded from a custom scheme
// cannot read file:// URLs at all. The bundled font is served from memory at a
// reserved host, so the page does not have to embed it.
final class PageSchemeHandler: NSObject, WKURLSchemeHandler {
    static let fontHost = "doctty-assets"
    static let fontPath = "/fonts/MonaSansVF.woff2"

    private let pagePath: String
    private var html: Data
    let font: Data
    // The directory the helper actually enforces; reported in `ready`.
    let readRoot: String?

    init(pagePath: String, html: Data, font: Data, readRoot: String) {
        self.pagePath = pagePath
        self.html = html
        self.font = font
        self.readRoot = PageSchemeHandler.realPath(readRoot)
    }

    func replaceHTML(_ html: Data) {
        self.html = html
    }

    private static func realPath(_ path: String) -> String? {
        guard let resolved = realpath(path, nil) else { return nil }
        defer { free(resolved) }
        return String(cString: resolved)
    }

    // Symlinks are resolved first, so a link inside the root cannot expose a
    // file outside it. Only regular files: a FIFO would block the main thread.
    private func readableFile(_ path: String) -> Data? {
        guard let root = readRoot, let real = PageSchemeHandler.realPath(path),
              real.hasPrefix(root.hasSuffix("/") ? root : root + "/"),
              let attributes = try? FileManager.default.attributesOfItem(atPath: real),
              attributes[.type] as? FileAttributeType == .typeRegular
        else { return nil }
        return FileManager.default.contents(atPath: real)
    }

    func webView(_ webView: WKWebView, start task: WKURLSchemeTask) {
        guard let url = task.request.url else { return }
        let path = url.path
        var body: Data?
        var mimeType = "application/octet-stream"
        // `url.host` is nil both without an authority and for a host Foundation
        // cannot decode (e.g. "%FF"); only the first is the file-read path.
        let rawHost = URLComponents(url: url, resolvingAgainstBaseURL: false)?
            .percentEncodedHost ?? ""
        switch url.host ?? (rawHost.isEmpty ? "" : "\u{0}undecodable") {
        case "", "localhost":
            if path == pagePath {
                body = html
                mimeType = "text/html"
            } else {
                body = readableFile(path)
                mimeType = UTType(filenameExtension: url.pathExtension)?.preferredMIMEType
                    ?? mimeType
            }
        case PageSchemeHandler.fontHost:
            if url.user == nil, url.password == nil, url.port == nil,
               path == PageSchemeHandler.fontPath, !font.isEmpty {
                body = font
                mimeType = "font/woff2"
            }
        default:
            break
        }
        guard let body else {
            task.didFailWithError(URLError(.fileDoesNotExist))
            return
        }
        task.didReceive(URLResponse(
            url: url, mimeType: mimeType, expectedContentLength: body.count,
            textEncodingName: path == pagePath ? "utf-8" : nil
        ))
        task.didReceive(body)
        task.didFinish()
    }

    func webView(_ webView: WKWebView, stop task: WKURLSchemeTask) {}
}

final class ViewportRunner: NSObject, WKNavigationDelegate {
    private let pageURL: URL
    private let scheme: String
    private let outputURL: URL
    private var width: CGFloat
    private var height: CGFloat
    // Snapshot width in pixels; 0 keeps the backing scale.
    private var pixelWidth: CGFloat
    private let webView: WKWebView
    private let handler: PageSchemeHandler
    private var documentHeight: Double = 0
    private var loaded = false
    // Bumped by every reload. Each asynchronous step of a load keeps the value it
    // started with and does nothing once it has changed, so a superseded load
    // cannot change state or send a reply.
    private var generation = 0
    private var navigation: WKNavigation?
    private var reloadPending = false
    private var loadPhase = "navigating"
    private let metricsStartedAt = Date()
    private var snapshotRequests = 0
    private var snapshotCompleted = 0
    private var lastSnapshotRequestedAt: Date?

    init(
        pageURL: URL, handler: PageSchemeHandler, scheme: String, outputURL: URL,
        width: CGFloat, height: CGFloat, pixelWidth: CGFloat
    ) {
        self.pageURL = pageURL
        self.scheme = scheme
        self.handler = handler
        self.outputURL = outputURL
        self.width = width
        self.height = height
        self.pixelWidth = pixelWidth
        let configuration = WKWebViewConfiguration()
        configuration.setURLSchemeHandler(handler, forURLScheme: scheme)
        self.webView = WKWebView(
            frame: CGRect(x: 0, y: 0, width: width, height: height * 2),
            configuration: configuration
        )
        super.init()
        webView.navigationDelegate = self
    }

    func start() {
        _ = NSApplication.shared
        navigation = webView.load(URLRequest(url: pageURL))
    }

    func webView(_ webView: WKWebView, didFinish navigation: WKNavigation!) {
        guard navigation === self.navigation else { return }
        loadPhase = "readiness"
        checkReady(attempt: 0, generation: generation)
    }

    func webView(_ webView: WKWebView, didFail navigation: WKNavigation!, withError error: Error) {
        guard navigation === self.navigation else { return }
        failLoad(error.localizedDescription)
    }

    func webView(
        _ webView: WKWebView,
        didFailProvisionalNavigation navigation: WKNavigation!,
        withError error: Error
    ) {
        guard navigation === self.navigation else { return }
        failLoad(error.localizedDescription)
    }

    // The initial load reports failure unsolicited; a reload answers its request.
    private func failLoad(_ message: String) {
        reloadPending = false
        // Not "navigating" or "readiness": no load is running any more. `loaded`
        // stays false, so snapshot, resize and outline keep replying error.
        loadPhase = "loaded"
        emit(["kind": "error", "message": message])
    }

    private func checkReady(attempt: Int, generation: Int) {
        let probe = """
        (() => ({
          height: Math.max(
            document.documentElement.scrollHeight,
            document.body ? document.body.scrollHeight : 0,
            document.documentElement.offsetHeight,
            window.innerHeight
          ),
          fontsReady: !document.fonts || document.fonts.status === "loaded",
          imagesReady: Array.from(document.images).every(img => img.complete)
        }))()
        """
        webView.evaluateJavaScript(probe) { result, error in
            guard generation == self.generation else { return }
            if let error {
                self.failLoad(error.localizedDescription)
                return
            }
            let values = result as? [String: Any] ?? [:]
            let fontsReady = values["fontsReady"] as? Bool ?? true
            let imagesReady = values["imagesReady"] as? Bool ?? true
            if (!fontsReady || !imagesReady) && attempt < 40 {
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.05) {
                    guard generation == self.generation else { return }
                    self.checkReady(attempt: attempt + 1, generation: generation)
                }
                return
            }
            self.documentHeight = (values["height"] as? NSNumber)?.doubleValue ?? Double(self.height)
            self.loaded = true
            self.loadPhase = "loaded"
            if generation == 0 {
                self.checkBundledFont(generation: generation) { fontError in
                    self.emit([
                        "kind": "ready", "height": self.documentHeight,
                        "readRoot": self.handler.readRoot.map { $0 as Any } ?? NSNull(),
                        "fontBytes": self.handler.font.count,
                        "fontError": fontError,
                    ])
                }
            } else {
                self.reloadPending = false
                self.emit(["kind": "reloaded", "height": self.documentHeight])
            }
        }
    }

    // Asks WebKit to load the reserved font URL through a face of its own, so the
    // page's own faces cannot change the answer. Calls `completion` at most once:
    // for the check's result, or for `true` (error) after 5 s, whichever is first.
    private func checkBundledFont(generation: Int, completion: @escaping (Bool) -> Void) {
        var finished = false
        func finish(_ fontError: Bool) {
            guard !finished, generation == self.generation else { return }
            finished = true
            completion(fontError)
        }
        let url = "\(scheme)://\(PageSchemeHandler.fontHost)\(PageSchemeHandler.fontPath)"
        let body = """
        await new FontFace("doctty-bundled-font-check", "url('\(url)')").load(); return true;
        """
        webView.callAsyncJavaScript(body, arguments: [:], in: nil, in: .page) { result in
            if case .success(let value) = result,
               CFGetTypeID(value as CFTypeRef) == CFBooleanGetTypeID(),
               (value as? Bool) == true {
                finish(false)
            } else {
                finish(true)
            }
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 5) { finish(true) }
    }

    func handle(_ request: [String: Any]) {
        guard let action = request["type"] as? String else { return }
        switch action {
        case "dimensions":
            emit(["kind": "dimensions", "height": documentHeight])
        case "metrics":
            emit([
                "kind": "metrics",
                "requests": snapshotRequests,
                "completed": snapshotCompleted,
                "uptimeSec": Date().timeIntervalSince(metricsStartedAt),
                "secondsSinceSnapshot": lastSnapshotRequestedAt.map {
                    Date().timeIntervalSince($0)
                } ?? -1,
                "loadPhase": loadPhase
            ])
        case "reload":
            guard let html = request["html"] as? String else {
                emit(["kind": "error", "message": "reload needs html"])
                return
            }
            if reloadPending {
                emit(["kind": "error", "message": "reload superseded"])
            }
            reloadPending = true
            generation += 1
            let current = generation
            handler.replaceHTML(Data(html.utf8))
            loaded = false
            loadPhase = "navigating"
            navigation = nil
            // A reused view may otherwise serve a changed image from its cache,
            // which a fresh launch never does.
            webView.configuration.websiteDataStore.removeData(
                ofTypes: [WKWebsiteDataTypeMemoryCache, WKWebsiteDataTypeDiskCache],
                modifiedSince: .distantPast
            ) {
                guard current == self.generation else { return }
                self.navigation = self.webView.load(URLRequest(url: self.pageURL))
            }
        case "resize":
            guard loaded else {
                emit(["kind": "error", "message": "document is not loaded"])
                return
            }
            let nextWidth = max(1, (request["width"] as? NSNumber)?.doubleValue ?? Double(width))
            let nextHeight = max(1, (request["height"] as? NSNumber)?.doubleValue ?? Double(height))
            width = CGFloat(nextWidth)
            height = CGFloat(nextHeight)
            pixelWidth = CGFloat(max(0, (request["pixelWidth"] as? NSNumber)?.doubleValue ?? 0))
            // Reflow the *same* loaded WKWebView. Do not compile/start a new
            // Swift process or reload the document on every terminal resize.
            webView.frame = CGRect(x: 0, y: 0, width: width, height: height * 2)
            webView.needsLayout = true
            webView.layoutSubtreeIfNeeded()
            // Let the resized viewport's DOM metrics settle before the next
            // outline query/snapshot. The snapshot itself has afterScreenUpdates.
            DispatchQueue.main.async {
                let probe = """
                (() => Math.max(
                  document.documentElement.scrollHeight,
                  document.body ? document.body.scrollHeight : 0,
                  document.documentElement.offsetHeight,
                  window.innerHeight
                ))()
                """
                self.webView.evaluateJavaScript(probe) { result, error in
                    if let error {
                        self.emit(["kind": "error", "message": error.localizedDescription])
                        return
                    }
                    self.documentHeight =
                        (result as? NSNumber)?.doubleValue ?? Double(self.height)
                    self.emit(["kind": "resized", "height": self.documentHeight])
                }
            }
        case "snapshot":
            snapshotRequests += 1
            lastSnapshotRequestedAt = Date()
            guard loaded else {
                emit(["kind": "error", "message": "document is not loaded"])
                return
            }
            let requestedY = max(0, (request["y"] as? NSNumber)?.doubleValue ?? 0)
            let maxY = max(0, documentHeight - Double(height * 2))
            let targetY = min(requestedY, maxY)
            let started = Date()
            webView.evaluateJavaScript("window.scrollTo(0, \(targetY)); window.scrollY") { result, error in
                if let error {
                    self.emit(["kind": "error", "message": error.localizedDescription])
                    return
                }
                let actualY = (result as? NSNumber)?.doubleValue ?? -1
                // afterScreenUpdates on WKSnapshotConfiguration already waits for
                // pending rendering updates. Avoid adding 40 ms to every prefetch.
                self.capture(started: started, requestedY: targetY, actualY: actualY)
            }
        case "outline":
            guard loaded else {
                emit(["kind": "error", "message": "document is not loaded"])
                return
            }
            // Collect a bounded, scroll-positioned text fallback once at startup.
            // These offsets come from the same DOM as the WebKit snapshots,
            // avoiding proportional source-line guesses during fast scrolling.
            let script = """
            (() => {
              const root = document.querySelector('article, .markdown-body') || document.body;
              const elements = Array.from(
                root.querySelectorAll('h1,h2,h3,h4,h5,h6,p,li,pre,table,img')
              );
              const stride = Math.max(1, Math.ceil(elements.length / 12000));
              const items = [];
              for (let i = 0; i < elements.length; i += stride) {
                const el = elements[i];
                // Parent list/code/table blocks already contain child content.
                const parent = el.parentElement;
                if (parent && parent.closest('li,pre,table')) continue;
                const rect = el.getBoundingClientRect();
                if (rect.height < 1 || rect.width < 1) continue;
                const tag = el.tagName.toLowerCase();
                let text = tag === 'img'
                  ? '[image] ' + (el.getAttribute('alt') || '')
                  : (el.textContent || '');
                text = text.replace(/\\s+/g, ' ').trim().slice(0, 160);
                if (!text) continue;
                if (/^h[1-6]$/.test(tag)) {
                  text = '#'.repeat(Number(tag[1])) + ' ' + text;
                } else if (tag === 'li') {
                  text = '• ' + text;
                } else if (tag === 'pre') {
                  text = '[code] ' + text;
                } else if (tag === 'table') {
                  text = '[table] ' + text;
                }
                const style = window.getComputedStyle(el);
                // Code keeps its own line breaks and indentation so the preview
                // has the same shape as the WebKit tile it stands in for.
                const code = tag === 'pre' ? {
                  lines: (el.textContent || '').replace(/\\t/g, '    ').split('\\n')
                    .slice(0, 400).map(line => line.slice(0, 240)),
                  paddingLeft: parseFloat(style.paddingLeft) || 0,
                  paddingTop: parseFloat(style.paddingTop) || 0
                } : {};
                while (code.lines && code.lines.length && !code.lines[code.lines.length - 1].trim()) {
                  code.lines.pop();
                }
                const normalizedColor = value => {
                  if (value.startsWith('rgba(') &&
                      Number(value.slice(value.lastIndexOf(',') + 1).replace(')', '').trim()) === 0) {
                    return '';
                  }
                  const match = value.match(/^rgba?\\((\\d+),\\s*(\\d+),\\s*(\\d+)/);
                  return match ? '#' + [match[1], match[2], match[3]]
                    .map(n => Number(n).toString(16).padStart(2, '0')).join('') : '';
                };
                // Tables keep their cell grid and images their file, so the
                // preview shows the same structure as the WebKit tile.
                const table = tag === 'table' ? {
                  // el.rows excludes the rows of nested tables.
                  cells: Array.from(el.rows).flatMap(row => Array.from(row.cells))
                    .slice(0, 400).map(cell => {
                    const box = cell.getBoundingClientRect();
                    const cellStyle = window.getComputedStyle(cell);
                    return {
                      x: Math.round(box.left + window.scrollX),
                      y: Math.round(box.top + window.scrollY),
                      width: Math.round(box.width),
                      height: Math.round(box.height),
                      text: (cell.textContent || '').replace(/\\s+/g, ' ').trim().slice(0, 120),
                      header: cell.tagName === 'TH',
                      paddingLeft: parseFloat(cellStyle.paddingLeft) || 0,
                      align: cellStyle.textAlign,
                      background: normalizedColor(cellStyle.backgroundColor) ||
                        normalizedColor(window.getComputedStyle(cell.parentElement).backgroundColor),
                      border: normalizedColor(cellStyle.borderTopColor)
                    };
                  })
                } : {};
                const image = tag === 'img' ? { src: el.currentSrc || el.src || '' } : {};
                items.push({
                  y: Math.round(rect.top + window.scrollY),
                  x: Math.round(rect.left + window.scrollX),
                  width: Math.round(rect.width),
                  height: Math.round(rect.height),
                  text,
                  tag,
                  fontSize: parseFloat(style.fontSize) || 16,
                  lineHeight: parseFloat(style.lineHeight) || 24,
                  weight: parseInt(style.fontWeight, 10) || 400,
                  color: normalizedColor(style.color),
                  background: normalizedColor(style.backgroundColor),
                  ...code,
                  ...table,
                  ...image
                });
              }
              return {
                background: (() => {
                  const background = window.getComputedStyle(document.body).backgroundColor;
                  const match = background.match(/^rgba?\\((\\d+),\\s*(\\d+),\\s*(\\d+)/);
                  return match ? '#' + [match[1], match[2], match[3]]
                    .map(n => Number(n).toString(16).padStart(2, '0')).join('') : '#ffffff';
                })(),
                items
              };
            })()
            """
            webView.evaluateJavaScript(script) { result, error in
                if let error {
                    self.emit(["kind": "error", "message": error.localizedDescription])
                    return
                }
                self.emit([
                    "kind": "outline",
                    "items": (result as? [String: Any])?["items"] as? [[String: Any]] ?? [],
                    "background": (result as? [String: Any])?["background"] as? String ?? "#ffffff"
                ])
            }
        case "select":
            // An intentional DOM-selection/clipboard bridge experiment, not mouse selection.
            let script = """
            (() => {
              const node = document.querySelector("article p, p, h1, body");
              if (!node) return "";
              const range = document.createRange();
              range.selectNodeContents(node);
              const selection = window.getSelection();
              selection.removeAllRanges();
              selection.addRange(range);
              return selection.toString().slice(0, 4096);
            })()
            """
            webView.evaluateJavaScript(script) { result, error in
                if let error {
                    self.emit(["kind": "error", "message": error.localizedDescription])
                } else {
                    self.emit(["kind": "selection", "text": result as? String ?? ""])
                }
            }
        case "link":
            guard loaded else {
                emit(["kind": "error", "message": "document is not loaded"])
                return
            }
            // The link at a page position while the page is scrolled to
            // `scrollY`, or the given one, and where a #fragment leads.
            let script = """
            let link = href;
            if (link === null) {
              window.scrollTo({ top: scrollY, behavior: "instant" });
              const hit = document.elementFromPoint(x, y - window.scrollY);
              link = hit?.closest("a[href]")?.getAttribute("href") ?? null;
            }
            const result = { href: link, target: null };
            if (!link?.trim().startsWith("#")) return result;
            let name = link.trim().slice(1);
            try { name = decodeURIComponent(name); } catch {}
            let element = ["user-content-" + name, name, "user-content-" + name.toLowerCase()]
              .map((id) => document.getElementById(id))
              .find(Boolean);
            if (!element) {
              if (name === "" || name.toLowerCase() === "top") result.target = 0;
              return result;
            }
            // Content of a closed <details> has no position; its <details> does.
            for (let closed; (closed = element.parentElement?.closest("details:not([open])"));) {
              element = closed;
            }
            result.target = element.getBoundingClientRect().top + window.scrollY;
            return result;
            """
            let arguments: [String: Any] = [
                "x": request["x"] as? NSNumber ?? 0,
                "y": request["y"] as? NSNumber ?? 0,
                "scrollY": request["scrollY"] as? NSNumber ?? 0,
                "href": request["href"] as? String ?? NSNull(),
            ]
            // A world of its own, so the page's scripts cannot change the answer.
            webView.callAsyncJavaScript(
                script, arguments: arguments, in: nil, in: .defaultClient
            ) { result in
                switch result {
                case .success(let value):
                    let found = value as? [String: Any] ?? [:]
                    self.emit([
                        "kind": "link",
                        "href": found["href"] as? String ?? NSNull(),
                        "target": found["target"] as? NSNumber ?? NSNull(),
                    ])
                case .failure(let error):
                    self.emit(["kind": "error", "message": error.localizedDescription])
                }
            }
        case "quit":
            exit(0)
        default:
            emit(["kind": "error", "message": "unknown request: \(action)"])
        }
    }

    // Kitty f=24,o=z payload. Snapshots are opaque, and terminal multiplexers
    // such as Herdr decode PNG to RGBA before forwarding it, so RGB sends a
    // quarter fewer bytes. Level 1 zlib is also smaller and faster than PNG
    // for these captures.
    static func zlibRGB(_ image: CGImage) -> Data? {
        let width = image.width, height = image.height
        // Raw Kitty pixels carry no color profile and are read as sRGB.
        var rgb = [UInt8](repeating: 0, count: width * height * 3)
        var rgba = [UInt8](repeating: 0, count: width * height * 4)
        let drawn = rgba.withUnsafeMutableBytes { buffer -> Bool in
            guard let context = CGContext(
                data: buffer.baseAddress, width: width, height: height, bitsPerComponent: 8,
                bytesPerRow: width * 4, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue
            ) else { return false }
            context.draw(image, in: CGRect(x: 0, y: 0, width: width, height: height))
            rgb.withUnsafeMutableBufferPointer { target in
                for pixel in 0..<(width * height) {
                    target[pixel * 3] = buffer[pixel * 4]
                    target[pixel * 3 + 1] = buffer[pixel * 4 + 1]
                    target[pixel * 3 + 2] = buffer[pixel * 4 + 2]
                }
            }
            return true
        }
        guard drawn else { return nil }
        var length = compressBound(uLong(rgb.count))
        var output = [UInt8](repeating: 0, count: Int(length))
        guard compress2(&output, &length, rgb, uLong(rgb.count), 1) == Z_OK else { return nil }
        return Data(output[0..<Int(length)])
    }

    // Resample to exactly `outWidth` x `outHeight`. WebKit truncates its own
    // scaled snapshot when the size is not an integer, so non-exact targets
    // are captured at an integer scale and resized here.
    private static func downsample(_ image: CGImage, outWidth: Int, outHeight: Int) -> CGImage? {
        guard let context = CGContext(
            data: nil, width: outWidth, height: outHeight, bitsPerComponent: 8,
            bytesPerRow: 0, space: CGColorSpace(name: CGColorSpace.sRGB)!,
            bitmapInfo: CGImageAlphaInfo.noneSkipLast.rawValue
        ) else { return nil }
        context.interpolationQuality = .high
        context.draw(image, in: CGRect(x: 0, y: 0, width: outWidth, height: outHeight))
        return context.makeImage()
    }

    private func capture(started: Date, requestedY: Double, actualY: Double) {
        let rect = CGRect(x: 0, y: 0, width: width, height: height * 2)
        let captureHeight = Double(rect.height)
        let backingScale = NSScreen.main?.backingScaleFactor ?? 1
        let hasTarget = pixelWidth > 0
        let targetWidth = Int(pixelWidth.rounded())
        let targetHeight = Int((captureHeight * Double(pixelWidth) / Double(width)).rounded())
        // WebKit's fractional scaling can return the right size with mis-scaled
        // content, so it is trusted only for no target or an exact 1:1 snapshot.
        let fastEligible = !hasTarget || pixelWidth == width * backingScale

        let captureStarted = Date()
        func snapshot(snapshotWidth: Double?, _ completion: @escaping (CGImage?, Error?) -> Void) {
            let configuration = WKSnapshotConfiguration()
            configuration.rect = rect
            if let snapshotWidth { configuration.snapshotWidth = NSNumber(value: snapshotWidth) }
            configuration.afterScreenUpdates = true
            webView.takeSnapshot(with: configuration) { image, error in
                completion(image?.cgImage(forProposedRect: nil, context: nil, hints: nil), error)
            }
        }
        func finish(_ captured: CGImage?, _ error: Error?, exact: Bool) {
            let captureMs = Date().timeIntervalSince(captureStarted) * 1000
            let encodeStarted = Date()
            if let error {
                self.emit(["kind": "error", "message": error.localizedDescription])
                return
            }
            guard
                let captured,
                let cgImage = exact
                    ? Self.downsample(captured, outWidth: targetWidth, outHeight: targetHeight)
                    : captured,
                let encoded = Self.zlibRGB(cgImage)
            else {
                self.emit(["kind": "error", "message": "could not encode viewport image"])
                return
            }
            let encodeMs = Date().timeIntervalSince(encodeStarted) * 1000
            do {
                let writeStarted = Date()
                try encoded.write(to: self.outputURL, options: .atomic)
                let writeMs = Date().timeIntervalSince(writeStarted) * 1000
                self.snapshotCompleted += 1
                self.emit([
                    "kind": "snapshot",
                    "requestedY": requestedY,
                    "actualY": actualY,
                    "height": self.documentHeight,
                    "elapsedMs": Date().timeIntervalSince(started) * 1000,
                    "captureMs": captureMs,
                    "encodeMs": encodeMs,
                    "writeMs": writeMs,
                    "imageWidth": cgImage.width,
                    "imageHeight": cgImage.height,
                    "captureHeight": captureHeight,
                    "imageBytes": encoded.count
                ])
            } catch {
                self.emit(["kind": "error", "message": error.localizedDescription])
            }
        }
        func exactCapture() {
            // One snapshot point per CSS point, so the backing scale is an
            // integer multiple and WebKit never truncates the rect.
            snapshot(snapshotWidth: Double(width)) { finish($0, $1, exact: true) }
        }

        guard fastEligible else { return exactCapture() }
        // snapshotWidth is in points; WebKit multiplies it by the backing scale.
        let fastWidth = hasTarget ? Double(pixelWidth / backingScale) : nil
        snapshot(snapshotWidth: fastWidth) { finish($0, $1, exact: false) }
    }

    private func emit(_ object: [String: Any]) {
        guard let data = try? JSONSerialization.data(withJSONObject: object) else { return }
        FileHandle.standardOutput.write(data)
        FileHandle.standardOutput.write(Data([10]))
    }
}

let args = CommandLine.arguments
// The first stdin line is {"html": "...", "font": "<base64>"}. A missing or
// undecodable font becomes empty bytes; `ready` reports the outcome.
func readPageHTML() -> (html: Data, font: Data)? {
    guard let line = readLine(),
          let page = (try? JSONSerialization.jsonObject(with: Data(line.utf8))) as? [String: Any],
          let html = page["html"] as? String
    else { return nil }
    let font = (page["font"] as? String).flatMap { Data(base64Encoded: $0) } ?? Data()
    return (Data(html.utf8), font)
}

guard args.count == 8,
      let width = Double(args[5]), let height = Double(args[6]),
      let pixelWidth = Double(args[7]),
      width > 0, height > 0, pixelWidth >= 0,
      let handler = readPageHTML().map({
          PageSchemeHandler(pagePath: args[2], html: $0.html, font: $0.font, readRoot: args[3])
      })
else {
    fputs("usage: webkit_viewport.swift SCHEME PAGE_PATH READ_ROOT OUTPUT WIDTH HEIGHT PIXEL_WIDTH\n", stderr)
    exit(2)
}

let scheme = args[1]
var pageComponents = URLComponents()
pageComponents.scheme = scheme
pageComponents.path = args[2]
guard let pageURL = pageComponents.url else {
    fputs("invalid page path: \(args[2])\n", stderr)
    exit(2)
}
let runner = ViewportRunner(
    pageURL: pageURL,
    handler: handler,
    scheme: scheme,
    outputURL: URL(fileURLWithPath: args[4]),
    width: CGFloat(width),
    height: CGFloat(height),
    pixelWidth: CGFloat(pixelWidth)
)
runner.start()

DispatchQueue.global(qos: .userInitiated).async {
    while let line = readLine() {
        guard let data = line.data(using: .utf8),
              let value = try? JSONSerialization.jsonObject(with: data),
              let request = value as? [String: Any]
        else { continue }
        DispatchQueue.main.async {
            runner.handle(request)
        }
    }
}
RunLoop.main.run()
