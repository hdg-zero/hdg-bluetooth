import QtQuick
import QtQuick.Shapes
import "../theme"

// Attente : un arc qui tourne. Arrêté quand il n'est pas visible, pour ne rien redessiner.
Shape {
    id: root

    property int size: 18
    property color color: Theme.accent

    implicitWidth: size
    implicitHeight: size
    preferredRendererType: Shape.CurveRenderer
    Accessible.role: Accessible.Animation
    Accessible.name: qsTr("En cours")

    ShapePath {
        strokeColor: root.color
        strokeWidth: Math.max(1.5, root.size / 9)
        fillColor: "transparent"
        capStyle: ShapePath.RoundCap

        PathAngleArc {
            centerX: root.size / 2
            centerY: root.size / 2
            radiusX: root.size / 2 - 1.5
            radiusY: radiusX
            startAngle: -90
            sweepAngle: 250
        }
    }

    RotationAnimation on rotation {
        running: root.visible
        from: 0
        to: 360
        duration: 900
        loops: Animation.Infinite
    }
}
