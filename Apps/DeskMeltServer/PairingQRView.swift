import AppKit
import CoreImage
import DMLocalization
import DMTheme
import DMTransport
import SwiftUI

/// A QR code with the server's address and pairing code (`PairingLink`), for clients to scan instead of
/// typing them. Resolves EasyTier virtual IP -> Tailscale -> local private NIC IP -> manual override.
struct PairingQRView: View {
    let controller: ServerController
    @State private var phase = Phase.loading
    @State private var manualHost = ""
    @State private var resolvedSource = ""

    private enum Phase {
        case loading
        case ready(NSImage, host: String)
        case failed(String)
    }

    var body: some View {
        VStack(spacing: 12) {
            switch phase {
            case .loading:
                ProgressView().frame(width: Self.side, height: Self.side)
            case .ready(let image, let host):
                Image(nsImage: image)
                    .interpolation(.none)
                    .resizable()
                    .frame(width: Self.side, height: Self.side)
                Text(verbatim: resolvedSource.isEmpty ? "\(host):\(controller.config.port)" : "\(host):\(controller.config.port) (\(resolvedSource))")
                    .font(.caption.monospaced())
                    .foregroundStyle(.secondary)
                    .textSelection(.enabled)
                Text(L10n.text("In DeskMelt on your iPad or iPhone, choose Add Server, then Scan QR Code."))
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .multilineTextAlignment(.center)
                    .fixedSize(horizontal: false, vertical: true)
            case .failed(let message):
                Label(message, systemImage: "exclamationmark.triangle.fill")
                    .font(.caption)
                    .foregroundStyle(DeskMeltTheme.warning)
                    .fixedSize(horizontal: false, vertical: true)
            }
            HStack(spacing: 6) {
                TextField(L10n.text("Manual host or EasyTier IP"), text: $manualHost)
                    .textFieldStyle(.roundedBorder)
                    .font(.caption)
                Button(L10n.text("Use")) {
                    let trimmed = manualHost.trimmingCharacters(in: .whitespacesAndNewlines)
                    if trimmed.isEmpty {
                        Task { await load() }
                    } else {
                        resolvedSource = L10n.text("Manual")
                        render(host: trimmed)
                    }
                }
                .controlSize(.small)
            }
        }
        .padding(16)
        .frame(width: Self.side + 32)
        .task(id: controller.settings.pairingCode) { await load() }
    }

    private static let side: CGFloat = 220

    private func load() async {
        phase = .loading
        let trimmedManual = manualHost.trimmingCharacters(in: .whitespacesAndNewlines)
        if !trimmedManual.isEmpty {
            resolvedSource = L10n.text("Manual")
            render(host: trimmedManual)
            return
        }
        if let resolved = await PeerAuthorizer.shared.resolveLocalAddress(bindOverride: controller.config.bindAddress) {
            resolvedSource = resolved.source
            render(host: resolved.address)
        } else {
            resolvedSource = ""
            phase = .failed(L10n.text("Could not determine an EasyTier, Tailscale, or local IP address. Enter one below."))
        }
    }

    private func render(host: String) {
        let link = PairingLink(host: host, port: controller.config.port, code: controller.settings.pairingCode,
                               name: controller.settings.serverName)
        if let text = link.url?.absoluteString, let image = Self.qrImage(for: text) {
            phase = .ready(image, host: host)
        } else {
            phase = .failed(L10n.text("The QR code could not be made."))
        }
    }

    /// Black modules on a white square with a quiet zone; scanners expect that whatever the appearance.
    private static func qrImage(for text: String) -> NSImage? {
        guard let filter = CIFilter(name: "CIQRCodeGenerator") else { return nil }
        filter.setValue(Data(text.utf8), forKey: "inputMessage")
        filter.setValue("M", forKey: "inputCorrectionLevel")
        guard let code = filter.outputImage else { return nil }
        let quietZone: CGFloat = 4
        let scale: CGFloat = 8
        let padded = code.transformed(by: CGAffineTransform(translationX: quietZone, y: quietZone))
        let extent = CGRect(x: 0, y: 0, width: code.extent.width + 2 * quietZone, height: code.extent.height + 2 * quietZone)
        let onWhite = padded.composited(over: CIImage(color: .white).cropped(to: extent))
        let scaled = onWhite.transformed(by: CGAffineTransform(scaleX: scale, y: scale))
        guard let cgImage = CIContext().createCGImage(scaled, from: scaled.extent) else { return nil }
        return NSImage(cgImage: cgImage, size: NSSize(width: cgImage.width, height: cgImage.height))
    }
}

/// Opens `PairingQRView` in a popover.
struct PairingQRButton<Label: View>: View {
    let controller: ServerController
    @ViewBuilder let label: Label
    @State private var isShown = false

    var body: some View {
        Button { isShown.toggle() } label: { label }
            .popover(isPresented: $isShown, arrowEdge: .bottom) { PairingQRView(controller: controller) }
    }
}
