// ---------------------------------------------------------------------------------------------
// Copyright (c) 2026 Sudosy Labs. All rights reserved.
// Licensed under the GNU Affero General Public License, version 3 only.
// See LICENSE in the project root for license information.
// SPDX-License-Identifier: AGPL-3.0-only
// ---------------------------------------------------------------------------------------------

//! Property lists in Apple's XML format, as far as a bundle's `Info.plist` and entitlements use
//! them: strings, booleans, arrays and dictionaries whose keys keep the order they were given.

use std::fmt::Write;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    String(String),
    Bool(bool),
    Array(Vec<Value>),
    Dictionary(Vec<(String, Value)>),
}

impl From<&str> for Value {
    fn from(text: &str) -> Self {
        Value::String(text.to_owned())
    }
}

impl From<String> for Value {
    fn from(text: String) -> Self {
        Value::String(text)
    }
}

impl From<bool> for Value {
    fn from(value: bool) -> Self {
        Value::Bool(value)
    }
}

/// A dictionary from `(key, value)` pairs, in their order.
pub fn dictionary<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Dictionary(
        entries
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}

/// The document: the XML declaration, Apple's DTD and `value` as its root.
pub fn document(value: &Value) -> String {
    let mut text = String::from(concat!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
        "<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" ",
        "\"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n",
        "<plist version=\"1.0\">\n",
    ));
    write_value(&mut text, value, 0);
    text.push_str("</plist>\n");
    text
}

fn write_value(text: &mut String, value: &Value, depth: usize) {
    let indent = "\t".repeat(depth);
    match value {
        Value::String(string) => {
            let _ = writeln!(text, "{indent}<string>{}</string>", escaped(string));
        }
        Value::Bool(true) => {
            let _ = writeln!(text, "{indent}<true/>");
        }
        Value::Bool(false) => {
            let _ = writeln!(text, "{indent}<false/>");
        }
        Value::Array(items) => {
            let _ = writeln!(text, "{indent}<array>");
            for item in items {
                write_value(text, item, depth + 1);
            }
            let _ = writeln!(text, "{indent}</array>");
        }
        Value::Dictionary(entries) => {
            let _ = writeln!(text, "{indent}<dict>");
            for (key, value) in entries {
                let _ = writeln!(text, "{indent}\t<key>{}</key>", escaped(key));
                write_value(text, value, depth + 1);
            }
            let _ = writeln!(text, "{indent}</dict>");
        }
    }
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_document_keeps_the_order_of_its_keys_and_escapes_text() {
        let value = dictionary([
            ("Name", "Fish & <Chips>".into()),
            ("Enabled", true.into()),
            ("List", Value::Array(vec!["a".into()])),
        ]);
        let expected = concat!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
            "<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" ",
            "\"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n",
            "<plist version=\"1.0\">\n",
            "<dict>\n",
            "\t<key>Name</key>\n",
            "\t<string>Fish &amp; &lt;Chips&gt;</string>\n",
            "\t<key>Enabled</key>\n",
            "\t<true/>\n",
            "\t<key>List</key>\n",
            "\t<array>\n",
            "\t\t<string>a</string>\n",
            "\t</array>\n",
            "</dict>\n",
            "</plist>\n",
        );
        assert_eq!(document(&value), expected);
    }
}
