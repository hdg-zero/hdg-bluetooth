//! Description des objets pour les outils génériques (`busctl`, D-Spy).

use crate::bus::Properties;
use std::{
    collections::{BTreeMap, BTreeSet},
    fmt::Write,
};

/// Méthode : nom, signature des arguments, signature du résultat.
type Method = (&'static str, &'static [&'static str], &'static [&'static str]);

const METHODS: &[(&str, &[Method])] = &[
    (
        "org.bluez.Adapter1",
        &[
            ("StartDiscovery", &[], &[]),
            ("StopDiscovery", &[], &[]),
            ("SetDiscoveryFilter", &["a{sv}"], &[]),
            ("GetDiscoveryFilters", &[], &["as"]),
            ("RemoveDevice", &["o"], &[]),
        ],
    ),
    (
        "org.bluez.Device1",
        &[
            ("Connect", &[], &[]),
            ("Disconnect", &[], &[]),
            ("ConnectProfile", &["s"], &[]),
            ("DisconnectProfile", &["s"], &[]),
            ("Pair", &[], &[]),
            ("CancelPairing", &[], &[]),
        ],
    ),
    (
        "org.bluez.AgentManager1",
        &[("RegisterAgent", &["o", "s"], &[]), ("UnregisterAgent", &["o"], &[]), ("RequestDefaultAgent", &["o"], &[])],
    ),
    (
        "org.bluez.ProfileManager1",
        &[("RegisterProfile", &["o", "s", "a{sv}"], &[]), ("UnregisterProfile", &["o"], &[])],
    ),
    (
        "org.bluez.Media1",
        &[
            ("RegisterEndpoint", &["o", "a{sv}"], &[]),
            ("UnregisterEndpoint", &["o"], &[]),
            ("RegisterPlayer", &["o", "a{sv}"], &[]),
            ("UnregisterPlayer", &["o"], &[]),
            ("RegisterApplication", &["o", "a{sv}"], &[]),
            ("UnregisterApplication", &["o"], &[]),
        ],
    ),
    ("org.bluez.MediaEndpoint1", &[("SetConfiguration", &["o", "a{sv}"], &[])]),
    (
        "org.bluez.MediaTransport1",
        &[("Acquire", &[], &["h", "q", "q"]), ("TryAcquire", &[], &["h", "q", "q"]), ("Release", &[], &[])],
    ),
    (
        "org.bluez.BatteryProviderManager1",
        &[("RegisterBatteryProvider", &["o"], &[]), ("UnregisterBatteryProvider", &["o"], &[])],
    ),
    ("io.github.hdg_zero.Bluetooth1", &[("Reset", &[], &[])]),
];

const WRITABLE: &[&str] = &[
    "Alias",
    "Powered",
    "Discoverable",
    "DiscoverableTimeout",
    "Pairable",
    "PairableTimeout",
    "Trusted",
    "Blocked",
    "WakeAllowed",
    "Volume",
    "Delay",
];

const STANDARD: &str = r#" <interface name="org.freedesktop.DBus.Introspectable">
  <method name="Introspect"><arg type="s" direction="out"/></method>
 </interface>
 <interface name="org.freedesktop.DBus.Peer">
  <method name="Ping"/>
 </interface>
 <interface name="org.freedesktop.DBus.Properties">
  <method name="Get"><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="v" direction="out"/></method>
  <method name="Set"><arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="v" direction="in"/></method>
  <method name="GetAll"><arg type="s" direction="in"/><arg type="a{sv}" direction="out"/></method>
  <signal name="PropertiesChanged"><arg type="s"/><arg type="a{sv}"/><arg type="as"/></signal>
 </interface>
"#;

const MANAGER: &str = r#" <interface name="org.freedesktop.DBus.ObjectManager">
  <method name="GetManagedObjects"><arg type="a{oa{sa{sv}}}" direction="out"/></method>
  <signal name="InterfacesAdded"><arg type="o"/><arg type="a{sa{sv}}"/></signal>
  <signal name="InterfacesRemoved"><arg type="o"/><arg type="as"/></signal>
 </interface>
"#;

pub fn document(
    path: &str,
    interfaces: Option<&BTreeMap<&'static str, Properties>>,
    children: &BTreeSet<&str>,
) -> String {
    let mut out = String::from(concat!(
        "<!DOCTYPE node PUBLIC \"-//freedesktop//DTD D-BUS Object Introspection 1.0//EN\"\n",
        " \"http://www.freedesktop.org/standards/dbus/1.0/introspect.dtd\">\n<node>\n",
    ));
    out.push_str(STANDARD);
    if path == "/" {
        out.push_str(MANAGER);
    }
    // Écrire dans une chaîne n'échoue jamais.
    for (name, properties) in interfaces.into_iter().flatten() {
        let _ = writeln!(out, " <interface name=\"{name}\">");
        let methods = METHODS.iter().find(|(interface, _)| interface == name).map_or(&[][..], |(_, m)| m);
        for (method, inputs, outputs) in methods {
            let _ = write!(out, "  <method name=\"{method}\">");
            for (direction, signatures) in [("in", inputs), ("out", outputs)] {
                for signature in *signatures {
                    let _ = write!(out, "<arg type=\"{signature}\" direction=\"{direction}\"/>");
                }
            }
            out.push_str("</method>\n");
        }
        for (property, value) in properties {
            let access = if WRITABLE.contains(property) { "readwrite" } else { "read" };
            let signature = value.value_signature();
            let _ = writeln!(out, "  <property name=\"{property}\" type=\"{signature}\" access=\"{access}\"/>");
        }
        out.push_str(" </interface>\n");
    }
    for child in children {
        let _ = writeln!(out, " <node name=\"{child}\"/>");
    }
    out.push_str("</node>\n");
    out
}
