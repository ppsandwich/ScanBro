import SwiftUI

@main
struct ScanBroApp: App {
    var body: some Scene {
        WindowGroup {
            ScannerWorkspaceView()
                .preferredColorScheme(.dark)
        }
    }
}
