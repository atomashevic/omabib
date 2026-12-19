import QtQuick
import QtQuick.Layouts
import QtQuick.Controls

// Shared by Overview and the PDF reader's Abstract pane.
ColumnLayout {
    id: root
    required property var app
    required property var theme
    spacing: theme.space(6)
    visible: !!app.selected

    property var result: null
    property string error: ""
    property bool expanded: false
    property int generation: 0
    property int limit: 12
    readonly property string refId: visible && app.opened && app.selected ? app.selected.id : ""
    readonly property string requestKey: refId + ":" + app.connectionEpoch + ":" + app.vaultRevision
    readonly property var items: result ? result.items : []
    readonly property int strong: items.filter(function (item) { return item.strength === "strong" }).length
    readonly property int weak: items.length - strong

    // Wait for keyboard navigation to settle and ignore replies for past selections.
    onRequestKeyChanged: {
        generation++
        result = null
        error = ""
        expanded = false
        limit = 12
        delay.restart()
    }
    Timer { id: delay; interval: 220; onTriggered: root.load(false) }
    function load(refresh) {
        if (!refId) return
        var ticket = ++generation
        error = ""
        function failed(message) {
            if (ticket === root.generation) root.error = message
        }
        if (app.rpc("vault_backlinks", {ref_id: refId, refresh: refresh}, function (r) {
            if (ticket === root.generation) root.result = r
        }, failed) < 0) failed("Service unavailable")
    }

    RowLayout {
        Layout.fillWidth: true
        SectionLabel { theme: root.theme; text: "In Obsidian" }
        Item { Layout.fillWidth: true }
        TextButton {
            objectName: "vaultRefresh"
            visible: !!root.error || !!(root.result && root.result.configured)
            theme: root.theme
            icon: "refresh"
            variant: "ghost"
            text: "Refresh"
            fontSize: root.theme.small
            onClicked: root.load(true)
        }
    }
    TextButton {
        objectName: "vaultSetup"
        visible: !!root.result && !root.result.configured
        theme: root.theme
        text: "Choose vaults in Settings"
        icon: "folder"
        onClicked: root.app.openSettings()
    }
    Text {
        Layout.fillWidth: true
        visible: text.length > 0
        text: root.error || (!root.result ? "Checking backlinks…"
            : root.result.incomplete ? "Some files or vaults could not be scanned."
            : root.result.configured && !root.items.length ? "No mentions in selected vaults." : "")
        color: root.error ? root.theme.warn : root.theme.muted
        font.family: root.theme.sans
        font.pixelSize: root.theme.small
        wrapMode: Text.Wrap
        textFormat: Text.PlainText
    }
    Repeater {
        model: root.items.slice(0, Math.min(root.limit, root.expanded ? root.items.length : root.strong))
        Rectangle {
            id: row
            required property var modelData
            objectName: "backlink:" + modelData.path
            Layout.fillWidth: true
            implicitHeight: content.implicitHeight + root.theme.space(16)
            radius: root.theme.radius
            color: mouse.containsMouse ? root.theme.hoverFill : root.theme.side
            RowLayout {
                id: content
                anchors { left: parent.left; right: parent.right; verticalCenter: parent.verticalCenter; margins: root.theme.space(10) }
                spacing: root.theme.space(8)
                Icon { theme: root.theme; name: row.modelData.kind === "canvas" ? "file" : "note"; color: root.theme.accentText }
                ColumnLayout {
                    Layout.fillWidth: true
                    spacing: root.theme.space(2)
                    Text {
                        Layout.fillWidth: true
                        text: row.modelData.title
                        color: root.theme.bright
                        font.family: root.theme.sans
                        font.weight: Font.Medium
                        font.pixelSize: root.theme.body
                        elide: Text.ElideRight
                        textFormat: Text.PlainText
                    }
                    Text {
                        Layout.fillWidth: true
                        text: row.modelData.vault + "/" + row.modelData.path
                        color: root.theme.muted
                        font.family: root.theme.sans
                        font.pixelSize: root.theme.small
                        elide: Text.ElideMiddle
                        textFormat: Text.PlainText
                    }
                    Text {
                        Layout.fillWidth: true
                        text: (row.modelData.kind === "canvas" ? "Canvas · " : "") + row.modelData.matches.join(" · ")
                        color: root.theme.accentText
                        font.family: root.theme.sans
                        font.pixelSize: root.theme.small
                        wrapMode: Text.Wrap
                        textFormat: Text.PlainText
                    }
                }
                Icon { theme: root.theme; name: "external"; color: root.theme.muted }
            }
            MouseArea {
                id: mouse
                anchors.fill: parent
                hoverEnabled: true
                cursorShape: Qt.PointingHandCursor
                acceptedButtons: Qt.LeftButton | Qt.RightButton
                onClicked: event => {
                    if (event.button === Qt.LeftButton) root.app.openExternal(row.modelData.obsidian_url)
                    else {
                        menu.path = row.modelData.path
                        menu.openAtPoint(row, event.x, event.y)
                    }
                }
            }
        }
    }
    MenuPopup {
        id: menu
        objectName: "vaultMenu"
        property string path: ""
        parent: Overlay.overlay
        theme: root.theme
        items: [{key: "copy", label: "Copy path", icon: "copy"}]
        onTriggered: root.app.copy(path)
    }
    TextButton {
        visible: root.limit < (root.expanded ? root.items.length : root.strong)
        theme: root.theme
        variant: "ghost"
        text: "Show more"
        onClicked: root.limit += 12
    }
    TextButton {
        objectName: "vaultMentions"
        visible: root.weak > 0 && root.limit >= root.strong
        theme: root.theme
        variant: "ghost"
        text: root.expanded ? "Hide mentions" : "+" + root.weak + (root.weak === 1 ? " mention" : " mentions")
        onClicked: {
            root.expanded = !root.expanded
            if (root.expanded) root.limit = Math.max(root.limit, root.strong + 12)
        }
    }
}
