import QtQuick
import QtQuick.Shapes
import "../theme"

// Logo : la rune du Bluetooth, dont une boucle se détache, l'appareil relié. Elle s'éteint avec
// l'adaptateur. Même dessin que data/hdg-bluetooth.svg.
Rectangle {
    id: root

    property bool lit: true
    property int size: 34

    implicitWidth: size
    implicitHeight: size
    radius: size * 0.26
    color: "#000000"
    border.width: 1
    border.color: Theme.borderStrong
    Accessible.ignored: true

    Shape {
        // Le dessin est décrit sur 512 points ; sa tuile en occupe 464, à partir de 24.
        readonly property real unit: root.size / 464

        x: -24 * unit
        y: -24 * unit
        width: 512
        height: 512
        scale: unit
        transformOrigin: Item.TopLeft
        preferredRendererType: Shape.CurveRenderer

        ShapePath {
            strokeColor: Theme.borderModal
            strokeWidth: 38
            fillColor: "transparent"
            joinStyle: ShapePath.MiterJoin
            miterLimit: 4
            capStyle: ShapePath.FlatCap
            PathSvg { path: "M 256 292 V 402 L 348 329 L 287 281 M 164 183 L 225 231 M 164 329 L 225 281" }
        }
        ShapePath {
            strokeColor: root.lit ? Theme.accent : Theme.borderModal
            strokeWidth: 38
            fillColor: "transparent"
            joinStyle: ShapePath.MiterJoin
            miterLimit: 4
            capStyle: ShapePath.FlatCap
            PathSvg { path: "M 256 220 V 110 L 348 183 L 287 231" }
        }
        ShapePath {
            strokeWidth: -1
            fillColor: root.lit ? Theme.textPrimary : Theme.textMuted
            PathAngleArc { centerX: 256; centerY: 256; radiusX: 24; radiusY: 24; startAngle: 0; sweepAngle: 360 }
        }
    }
}
