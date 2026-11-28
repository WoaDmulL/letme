//! Match rules: which messages a connection wants beyond its replies.

use super::message::{Kind, Message};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Rule {
    kind: Kind,
    sender: Option<String>,
    path: Option<String>,
    interface: Option<String>,
    member: Option<String>,
}

impl Rule {
    /// A signal from `sender`; `path` and `member` narrow it when given.
    pub(crate) fn signal(
        sender: &str,
        path: Option<&str>,
        interface: &str,
        member: Option<&str>,
    ) -> Self {
        Self {
            kind: Kind::Signal,
            sender: Some(sender.to_owned()),
            path: path.map(str::to_owned),
            interface: Some(interface.to_owned()),
            member: member.map(str::to_owned),
        }
    }

    /// A call of `member` on the object at `path`, of any interface: a caller may name none.
    pub(crate) fn method_call(path: &str, member: &str) -> Self {
        Self {
            kind: Kind::MethodCall,
            sender: None,
            path: Some(path.to_owned()),
            interface: None,
            member: Some(member.to_owned()),
        }
    }

    pub(crate) fn is_signal(&self) -> bool {
        self.kind == Kind::Signal
    }

    /// The rule as `org.freedesktop.DBus.AddMatch` takes it.
    pub(crate) fn text(&self) -> String {
        let kind = match self.kind {
            Kind::MethodCall => "method_call",
            Kind::MethodReturn => "method_return",
            Kind::Error => "error",
            Kind::Signal => "signal",
        };
        let mut text = format!("type='{kind}'");
        let keys = [
            ("sender", self.sender.as_deref()),
            ("path", self.path.as_deref()),
            ("interface", self.interface.as_deref()),
            ("member", self.member.as_deref()),
        ];
        for (key, value) in keys {
            if let Some(value) = value {
                let value = value.replace('\'', r"'\''");
                text.push_str(&[",", key, "='", &value, "'"].concat());
            }
        }
        text
    }

    /// Whether `message` matches, apart from its sender. A message names its sender by its
    /// unique name, and only the bus knows which unique name owns a well-known one; the bus
    /// applies that part of the rule.
    pub(crate) fn matches(&self, message: &Message) -> bool {
        message.kind == self.kind
            && self
                .interface
                .as_ref()
                .is_none_or(|interface| message.interface.as_ref() == Some(interface))
            && self
                .path
                .as_ref()
                .is_none_or(|path| message.path.as_ref() == Some(path))
            && self
                .member
                .as_ref()
                .is_none_or(|member| message.member.as_ref() == Some(member))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const REQUEST: &str = "/org/freedesktop/portal/desktop/request/1_7/letme1";

    fn response(path: &str) -> Message {
        Message::signal(
            path,
            "org.freedesktop.portal.Request",
            "Response",
            Vec::new(),
        )
    }

    #[test]
    fn a_signal_rule_lists_each_key_it_has() {
        let rule = Rule::signal(
            "org.freedesktop.portal.Desktop",
            Some(REQUEST),
            "org.freedesktop.portal.Request",
            Some("Response"),
        );
        let expected = format!(
            "type='signal',sender='org.freedesktop.portal.Desktop',path='{REQUEST}',\
             interface='org.freedesktop.portal.Request',member='Response'"
        );
        assert_eq!(rule.text(), expected);
    }

    #[test]
    fn a_quote_in_a_value_is_escaped() {
        let rule = Rule::signal("a", None, "it's", None);
        assert_eq!(rule.text(), r"type='signal',sender='a',interface='it'\''s'");
    }

    #[test]
    fn a_rule_matches_its_path_interface_and_member() {
        let rule = Rule::signal(
            "org.freedesktop.portal.Desktop",
            Some(REQUEST),
            "org.freedesktop.portal.Request",
            None,
        );
        assert!(rule.matches(&response(REQUEST)));
        assert!(!rule.matches(&response(
            "/org/freedesktop/portal/desktop/request/1_7/other"
        )));
        let call = Rule::method_call(REQUEST, "Response");
        assert!(!call.matches(&response(REQUEST)));
    }

    #[test]
    fn a_method_call_rule_takes_a_call_that_names_no_interface() {
        let rule = Rule::method_call("/", "result");
        let mut call = Message::method_call(":1.5", "/", "", "result", Vec::new());
        call.interface = None;
        assert!(rule.matches(&call));
        call.member = Some("other".to_owned());
        assert!(!rule.matches(&call));
    }
}
