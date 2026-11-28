import AppKit
import SwiftUI

struct RootView: View {
    @EnvironmentObject var model: AppModel

    var body: some View {
        let pal = Pal(model.snap.palette)
        let typo = Typo(model.snap.prefs)
        ZStack(alignment: .bottom) {
            VStack(spacing: 0) {
                NavShell()
                Hairline()
                ComposerBar()
            }
            ToastStack().padding(.bottom, 52)
            if model.paletteOpen { CommandPaletteView() }
        }
        .background(pal.bg)
        .environment(\.pal, pal)
        .environment(\.typo, typo)
        .font(typo.body)
        .foregroundColor(pal.text)
        .preferredColorScheme(pal.dark ? .dark : .light)
        .modifier(DialogsModifier())
    }
}

/// The navigation shell (Modern rail, Classic tree or Studio strip) with
/// the active tab's content beside or beneath it.
struct NavShell: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal

    var body: some View {
        switch model.snap.prefs.navStyle {
        case "classic":
            HStack(spacing: 0) {
                if model.snap.prefs.sidebarOpen {
                    ClassicSidebar().frame(width: 150)
                    VHairline()
                } else {
                    ClassicStrip().frame(width: 27)
                    VHairline()
                }
                ContentArea()
            }
        case "studio":
            VStack(spacing: 0) {
                StudioChrome()
                Hairline()
                ContentArea()
            }
        default:
            HStack(spacing: 0) {
                NetworkRail().frame(width: 57)
                if model.snap.prefs.sidebarOpen && !model.snap.appLevel {
                    ChannelColumn()
                }
                ContentArea()
            }
        }
    }
}

/// Dispatches on the active tab.
struct ContentArea: View {
    @EnvironmentObject var model: AppModel
    @Environment(\.pal) var pal

    var body: some View {
        let tab = model.snap.active
        Group {
            switch tab.k {
            case "server": ServerTab()
            case "channel": ChannelTab()
            case "private": PrivateTab()
            case "dccChat": DccChatTab()
            // per network, so its filter field starts from that network's filter
            case "channelList": ChannelListTab().id(tab.s)
            case "motd": MotdTab()
            case "dcc": TransfersTab()
            case "xdcc": XdccTab()
            default: EmptyTab()
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .background(pal.bg)
    }
}
