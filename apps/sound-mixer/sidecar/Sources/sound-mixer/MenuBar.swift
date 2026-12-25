import AppKit
import MixerCore
import SwiftUI

/// What the popover shows. Used on the main thread only.
final class MixerModel: ObservableObject, @unchecked Sendable {
    @Published private(set) var snapshot = MixerSnapshot()
    var host: MixerHost?

    func update(_ snapshot: MixerSnapshot) {
        self.snapshot = snapshot
    }

    func set(_ id: String, volume: Int? = nil, muted: Bool? = nil) {
        host?.post { mixer in
            // It fails only for an app that left the list a moment ago.
            try? mixer.set(id, volume: volume, muted: muted)
        }
    }

    func reset() {
        host?.post { $0.reset() }
    }
}

/// The menu bar item and its popover.
final class MenuBar: NSObject, NSApplicationDelegate {
    private let model: MixerModel
    private let popover = NSPopover()
    private var item: NSStatusItem?

    init(_ model: MixerModel) {
        self.model = model
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        popover.behavior = .transient
        let content = NSHostingController(rootView: MixerView(model: model))
        content.sizingOptions = .preferredContentSize
        popover.contentViewController = content

        let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
        item.button?.image = NSImage(systemSymbolName: "slider.vertical.3", accessibilityDescription: "Sound mixer")
        item.button?.toolTip = "Sound mixer"
        item.button?.target = self
        item.button?.action = #selector(toggle)
        self.item = item
    }

    @objc private func toggle() {
        guard let button = item?.button else { return }
        if popover.isShown {
            popover.performClose(nil)
        } else {
            // Without this, a click elsewhere does not close the popover.
            NSApplication.shared.activate(ignoringOtherApps: true)
            popover.show(relativeTo: button.bounds, of: button, preferredEdge: .minY)
        }
    }
}

struct MixerView: View {
    @ObservedObject var model: MixerModel

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack {
                Text("Sound mixer").font(.headline)
                Spacer()
                Button("Reset") { model.reset() }
                    .help("Every app back to full volume")
            }
            if model.snapshot.capture == .waiting { PermissionNote() }
            if model.snapshot.apps.isEmpty {
                Text("No app is playing sound.").foregroundStyle(.secondary)
            }
            ForEach(model.snapshot.apps) { app in
                AppRow(app: app, model: model)
            }
        }
        .padding(14)
        .frame(width: 320)
    }
}

struct PermissionNote: View {
    static let settings = URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture")!

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text("No sound reaches the mixer, so volumes are not in effect.").bold()
            Text("""
            If the app is playing, allow "bricolo node" under Screen & System Audio Recording, then restart \
            the node. Apps keep their normal sound until then.
            """)
            Button("Open Settings") { NSWorkspace.shared.open(PermissionNote.settings) }
        }
        .font(.callout)
        .fixedSize(horizontal: false, vertical: true)
        .padding(10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(Color.orange.opacity(0.15), in: RoundedRectangle(cornerRadius: 8))
    }
}

struct AppRow: View {
    let app: AppState
    let model: MixerModel
    /// The slider's place during a drag, when the mixer's answers lag behind.
    @State private var dragged: Double?
    @State private var dragging = false

    var body: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 8) {
                Image(nsImage: icon).resizable().frame(width: 22, height: 22)
                VStack(alignment: .leading, spacing: 0) {
                    HStack {
                        Text(app.name).lineLimit(1)
                        Spacer()
                        Text(app.muted ? "muted" : "\(Int(shown.rounded()))%")
                            .monospacedDigit()
                            .foregroundStyle(.secondary)
                    }
                    Slider(value: volume, in: 0...100) { editing in
                        dragging = editing
                        if !editing { dragged = nil }
                    }
                    .controlSize(.small)
                    .accessibilityLabel("Volume of \(app.name)")
                }
                Button {
                    model.set(app.id, muted: !app.muted)
                } label: {
                    Image(systemName: app.muted ? "speaker.slash.fill" : "speaker.wave.2.fill").frame(width: 20)
                }
                .buttonStyle(.borderless)
                .help(app.muted ? "Unmute" : "Mute")
                .accessibilityLabel(app.muted ? "Unmute \(app.name)" : "Mute \(app.name)")
            }
            if let error = app.error {
                Text("At normal volume: \(error)").font(.caption).foregroundStyle(.red)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    private var shown: Double { dragged ?? Double(app.volume) }

    private var volume: Binding<Double> {
        Binding(get: { shown }, set: { value in
            if dragging { dragged = value }
            model.set(app.id, volume: Int(value.rounded()))
        })
    }

    private var icon: NSImage {
        if let path = app.path { return NSWorkspace.shared.icon(forFile: path) }
        return NSImage(systemSymbolName: "waveform", accessibilityDescription: nil) ?? NSImage()
    }
}
