import Testing
@testable import MixerCore

@Suite struct AppsTests {
    let chrome = "/Applications/Google Chrome.app"
    let safari = "/System/Cryptexes/App/System/Applications/Safari.app"

    func info(_ path: String) -> AppInfo? {
        [chrome: AppInfo(bundleID: "com.google.Chrome", name: "Google Chrome"),
         safari: AppInfo(bundleID: "com.apple.Safari", name: "Safari")][path]
    }

    @Test func findsTheOutermostBundle() {
        #expect(outermostApp("\(chrome)/Contents/Frameworks/X.framework/Helpers/Google Chrome Helper.app/Contents/MacOS/Google Chrome Helper") == chrome)
        #expect(outermostApp("/usr/bin/afplay") == nil)
        #expect(outermostApp("/opt/.app/tool") == nil)
        #expect(outermostApp(nil) == nil)
    }

    @Test func putsHelpersUnderTheirApp() {
        let processes = [
            AudioProcess(object: 9, pid: 2, bundleID: "com.google.Chrome.helper",
                         path: "\(chrome)/Contents/Helpers/Google Chrome Helper.app/Contents/MacOS/Google Chrome Helper"),
            AudioProcess(object: 3, pid: 1, bundleID: "com.google.Chrome",
                         path: "\(chrome)/Contents/MacOS/Google Chrome", playing: false),
            AudioProcess(object: 5, pid: 4, bundleID: "com.apple.WebKit.GPU",
                         path: "/System/Library/Frameworks/WebKit.framework/XPCServices/com.apple.WebKit.GPU.xpc/Contents/MacOS/com.apple.WebKit.GPU",
                         responsiblePath: "\(safari)/Contents/MacOS/Safari"),
        ]
        let groups = groupApps(processes, excluding: 0, appInfo: info)
        #expect(groups == [
            AppGroup(id: "com.google.Chrome", name: "Google Chrome", path: chrome, objects: [3, 9], playing: true),
            AppGroup(id: "com.apple.Safari", name: "Safari", path: safari, objects: [5], playing: true),
        ])
    }

    @Test func anAppInsideItsOwnBundleIsNotItsLauncher() {
        // Chrome started from a terminal: macOS holds the terminal responsible.
        let process = AudioProcess(object: 1, pid: 1, path: "\(chrome)/Contents/MacOS/Google Chrome",
                                   responsiblePath: "/Applications/Term.app/Contents/MacOS/Term")
        #expect(groupApps([process], excluding: 0, appInfo: info).map(\.id) == ["com.google.Chrome"])
    }

    @Test func namesProgramsWithoutABundle() {
        let groups = groupApps([
            AudioProcess(object: 1, pid: 1, path: "/opt/tools/bin/ffplay"),
            AudioProcess(object: 2, pid: 2, path: "/Applications/Odd.app/Contents/MacOS/Odd"),
            AudioProcess(object: 3, pid: 3),
        ], excluding: 0, appInfo: info)
        #expect(groups.map(\.id) == ["name:ffplay", "name:Odd"])
        #expect(groups.map(\.name) == ["ffplay", "Odd"])
    }

    @Test func leavesTheMixerItselfOut() {
        #expect(groupApps([player(1, "a")], excluding: 1001, appInfo: info).isEmpty)
    }
}
