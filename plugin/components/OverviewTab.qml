import QtQuick
import QtQuick.Layouts
import "Format.js" as Format
import "OverviewText.js" as OverviewText

// Abstract in a readable column, then the reference's facts.
ScrollPane {
    id: root

    required property var app
    readonly property var ref: app.selected
    readonly property var fields: ref && ref.fields ? ref.fields : ({})
    readonly property string arxiv: Format.arxivId(ref)

    RowLayout {
        Layout.fillWidth: true
        SectionLabel { theme: root.theme; text: "Abstract" }
        Item { Layout.fillWidth: true }
        TextButton {
            theme: root.theme
            visible: !!(root.ref && root.ref.abstract)
            variant: "ghost"
            icon: "copy"
            fontSize: root.theme.small
            text: "Copy"
            onClicked: root.app.copy(root.ref.abstract)
        }
    }

    ReadingText {
        objectName: "abstractText"
        Layout.fillWidth: true
        Layout.topMargin: -root.theme.space(6)
        visible: !!(root.ref && root.ref.abstract)
        theme: root.theme
        text: root.ref && root.ref.abstract ? "<p style=\"margin:0; line-height:160%\">" + OverviewText.escapeHtml(root.ref.abstract) + "</p>" : ""
    }

    Rectangle {
        Layout.fillWidth: true
        visible: !!root.ref && !root.ref.abstract
        implicitHeight: missing.implicitHeight + root.theme.space(28)
        color: root.theme.side
        border.width: 1
        border.color: root.theme.line
        radius: root.theme.radiusLarge
        RowLayout {
            id: missing
            anchors.fill: parent
            anchors.margins: root.theme.space(14)
            spacing: root.theme.space(10)
            Icon { theme: root.theme; name: "alert"; color: root.theme.warn }
            Text {
                Layout.fillWidth: true
                text: "No abstract yet. Fill metadata looks it up by DOI or arXiv ID."
                color: root.theme.muted
                font.family: root.theme.sans
                font.pixelSize: root.theme.body
                wrapMode: Text.Wrap
                textFormat: Text.PlainText
            }
            TextButton { theme: root.theme; icon: "refresh"; text: "Fill metadata"; busy: root.app.metadataBusy; onClicked: root.app.lookupMetadata() }
        }
    }

    Rectangle {
        Layout.fillWidth: true
        Layout.topMargin: root.theme.space(6)
        visible: !!root.ref
        implicitHeight: facts.implicitHeight + root.theme.space(36)
        radius: root.theme.radiusLarge
        color: root.theme.side
        border.color: root.theme.line

    GridLayout {
        id: facts
        anchors { left: parent.left; right: parent.right; top: parent.top; margins: root.theme.space(18); leftMargin: root.theme.space(20); rightMargin: root.theme.space(20) }
        columns: 3
        columnSpacing: root.theme.space(24)
        rowSpacing: root.theme.space(16)
        Repeater {
            model: root.ref ? [
                {k: "Type", v: root.ref.entry_type || ""},
                {k: "Venue", v: Format.venue(root.ref)},
                {k: "Volume · pages", v: [root.fields.volume ? "vol. " + root.fields.volume : "", root.fields.number ? "no. " + root.fields.number : "", root.fields.pages ? "pp. " + root.fields.pages : ""].filter(function (s) { return !!s }).join(" · ")},
                {k: "DOI", v: root.fields.doi || "", url: root.fields.doi ? "https://doi.org/" + root.fields.doi : ""},
                {k: "arXiv", v: root.arxiv, url: root.arxiv ? "https://arxiv.org/abs/" + root.arxiv : ""},
                {k: "URL", v: root.fields.url && !root.fields.doi && !root.arxiv ? root.fields.url.replace(/^https?:\/\//, "") : "", url: root.fields.url || ""},
                {k: "PDF", v: root.ref.pdf_path ? Format.basename(root.ref.pdf_path) : "none linked"},
                {k: "Added", v: Format.shortDate(root.ref.created_at)},
                {k: "Citation key", v: root.ref.citekey || "", mono: true}
            ].filter(function (e) { return e.v !== "" }) : []
            ColumnLayout {
                required property var modelData
                Layout.fillWidth: true
                Layout.preferredWidth: 1
                Layout.alignment: Qt.AlignTop
                spacing: root.theme.space(3)
                Text {
                    text: modelData.k
                    color: root.theme.muted
                    font.family: root.theme.sans
                    font.pixelSize: root.theme.small
                    textFormat: Text.PlainText
                }
                Text {
                    Layout.fillWidth: true
                    text: modelData.url ? "<a href=\"" + OverviewText.escapeHtml(modelData.url) + "\">" + OverviewText.escapeHtml(modelData.v) + "</a>" : modelData.v
                    textFormat: modelData.url ? Text.StyledText : Text.PlainText
                    color: root.theme.bright
                    linkColor: root.theme.accentText
                    font.family: modelData.mono ? root.theme.mono : root.theme.sans
                    font.pixelSize: modelData.mono ? root.theme.small : root.theme.body
                    font.weight: Font.Medium
                    elide: Text.ElideRight
                    onLinkActivated: link => root.app.openExternal(link)
                    HoverHandler { enabled: !!modelData.url; cursorShape: Qt.PointingHandCursor }
                }
            }
        }
    }
    }

    ColumnLayout {
        Layout.fillWidth: true
        visible: !!(root.ref && root.ref.projects && root.ref.projects.length)
        spacing: root.theme.space(6)
        SectionLabel { theme: root.theme; text: "Projects" }
        Flow {
            Layout.fillWidth: true
            spacing: root.theme.space(6)
            Repeater {
                model: root.ref && root.ref.projects ? root.ref.projects : []
                Chip { required property var modelData; theme: root.theme; icon: "folder"; text: modelData.name }
            }
        }
    }

    VaultLinks { Layout.fillWidth: true; app: root.app; theme: root.theme }
}
