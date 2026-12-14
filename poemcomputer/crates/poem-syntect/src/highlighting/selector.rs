use crate::parsing::{MatchPower, ParseScopeError, Scope, ScopeStack};
use serde_derive::{Deserialize, Serialize};
use std::str::FromStr;

/// 一个选择器，由一个要匹配的栈和一个可能要从匹配中排除的栈组成。
///
/// 您可能想要使用 [`ScopeSelectors`]，它与此类似，但支持并集。
///
/// [`ScopeSelectors`]: struct.ScopeSelectors.html
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ScopeSelector {
    pub path: ScopeStack,
    pub excludes: Vec<ScopeStack>,
}

/// 一个选择器集合，匹配其任何组件选择器所匹配的任何内容。

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ScopeSelectors {
    /// 这些选择器，如果其中任何一个匹配，则此匹配。
    pub selectors: Vec<ScopeSelector>,
}

impl ScopeSelector {
    /// 检查此选择器是否匹配给定的作用域栈。
    ///
    /// 更多信息请参见 [`ScopeSelectors::does_match`]。
    ///
    /// [`ScopeSelectors::does_match`]: struct.ScopeSelectors.html#method.does_match
    pub fn does_match(&self, stack: &[Scope]) -> Option<MatchPower> {
        // 如果有任何排除项，并且其中任何一个匹配，则此选择器不匹配。
        if self
            .excludes
            .iter()
            .any(|sel| sel.is_empty() || sel.does_match(stack).is_some())
        {
            return None;
        }
        if self.path.is_empty() {
            // 一个空的作用域选择器始终以分数1匹配。
            Some(MatchPower(0o1u64 as f64))
        } else {
            self.path.does_match(stack)
        }
    }

    /// 如果此选择器实际上只是单个作用域，则返回它。
    pub fn extract_single_scope(&self) -> Option<Scope> {
        if self.path.len() > 1 || !self.excludes.is_empty() || self.path.is_empty() {
            return None;
        }
        Some(self.path.as_slice()[0])
    }

    /// 提取所有选择器以生成CSS。
    pub fn extract_scopes(&self) -> Vec<Scope> {
        self.path.scopes.clone()
    }
}

impl FromStr for ScopeSelector {
    type Err = ParseScopeError;

    /// 解析一个作用域栈，其后可选地跟随一个或多个“ -”以及一个要排除的作用域栈。
    fn from_str(s: &str) -> Result<ScopeSelector, ParseScopeError> {
        let mut excludes = Vec::new();
        let mut path_str: &str = "";
        for (i, selector) in s.split(" -").enumerate() {
            if i == 0 {
                path_str = selector;
            } else {
                excludes.push(ScopeStack::from_str(selector)?);
            }
        }
        Ok(ScopeSelector {
            path: ScopeStack::from_str(path_str)?,
            excludes,
        })
    }
}

impl ScopeSelectors {
    /// 检查给定的任何选择器是否匹配给定的作用域栈。
    ///
    /// 如果匹配，则返回匹配分数。分数越高表示匹配越强。分数根据
    /// [https://manual.macromates.com/en/scope_selectors](https://manual.macromates.com/en/scope_selectors)中的规则排序。
    ///
    /// # 示例
    ///
    /// ```
    /// use syntect::parsing::{ScopeStack, MatchPower};
    /// use syntect::highlighting::ScopeSelectors;
    /// use std::str::FromStr;
    /// assert_eq!(ScopeSelectors::from_str("a.b, a e.f - c k, e.f - a.b").unwrap()
    ///     .does_match(ScopeStack::from_str("a.b c.d j e.f").unwrap().as_slice()),
    ///     Some(MatchPower(0o2001u64 as f64)));
    /// ```
    pub fn does_match(&self, stack: &[Scope]) -> Option<MatchPower> {
        self.selectors
            .iter()
            .filter_map(|sel| sel.does_match(stack))
            .max()
    }
}

impl FromStr for ScopeSelectors {
    type Err = ParseScopeError;

    /// 解析由逗号或管道符分隔的一系列选择器。
    fn from_str(s: &str) -> Result<ScopeSelectors, ParseScopeError> {
        let mut selectors = Vec::new();
        for selector in s.split(&[',', '|'][..]) {
            selectors.push(ScopeSelector::from_str(selector)?)
        }
        Ok(ScopeSelectors { selectors })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn selectors_work() {
        use std::str::FromStr;
        let sels = ScopeSelectors::from_str(
            "source.php meta.preprocessor - string.quoted, \
                                             source string",
        )
        .unwrap();
        assert_eq!(sels.selectors.len(), 2);
        let first_sel = &sels.selectors[0];
        assert_eq!(format!("{:?}", first_sel),
                   "ScopeSelector { path: ScopeStack { clear_stack: [], scopes: [<source.php>, <meta.preprocessor>] }, excludes: [ScopeStack { clear_stack: [], scopes: [<string.quoted>] }] }");

        let sels = ScopeSelectors::from_str(
            "source.php meta.preprocessor -string.quoted|\
                                             source string",
        )
        .unwrap();
        assert_eq!(sels.selectors.len(), 2);
        let first_sel = &sels.selectors[0];
        assert_eq!(format!("{:?}", first_sel),
                   "ScopeSelector { path: ScopeStack { clear_stack: [], scopes: [<source.php>, <meta.preprocessor>] }, excludes: [ScopeStack { clear_stack: [], scopes: [<string.quoted>] }] }");

        let sels = ScopeSelectors::from_str(
            "text.xml meta.tag.preprocessor.xml punctuation.separator.key-value.xml",
        )
        .unwrap();
        assert_eq!(sels.selectors.len(), 1);
        let first_sel = &sels.selectors[0];
        assert_eq!(format!("{:?}", first_sel),
                   "ScopeSelector { path: ScopeStack { clear_stack: [], scopes: [<text.xml>, <meta.tag.preprocessor.xml>, <punctuation.separator.key-value.xml>] }, excludes: [] }");

        let sels = ScopeSelectors::from_str("text.xml meta.tag.preprocessor.xml punctuation.separator.key-value.xml - text.html - string")
            .unwrap();
        assert_eq!(sels.selectors.len(), 1);
        let first_sel = &sels.selectors[0];
        assert_eq!(format!("{:?}", first_sel),
                   "ScopeSelector { path: ScopeStack { clear_stack: [], scopes: [<text.xml>, <meta.tag.preprocessor.xml>, <punctuation.separator.key-value.xml>] }, excludes: [ScopeStack { clear_stack: [], scopes: [<text.html>] }, ScopeStack { clear_stack: [], scopes: [<string>] }] }");

        let sels = ScopeSelectors::from_str("text.xml meta.tag.preprocessor.xml punctuation.separator.key-value.xml - text.html - string, source - comment")
            .unwrap();
        assert_eq!(sels.selectors.len(), 2);
        let first_sel = &sels.selectors[0];
        assert_eq!(format!("{:?}", first_sel),
                   "ScopeSelector { path: ScopeStack { clear_stack: [], scopes: [<text.xml>, <meta.tag.preprocessor.xml>, <punctuation.separator.key-value.xml>] }, excludes: [ScopeStack { clear_stack: [], scopes: [<text.html>] }, ScopeStack { clear_stack: [], scopes: [<string>] }] }");
        let second_sel = &sels.selectors[1];
        assert_eq!(format!("{:?}", second_sel),
                   "ScopeSelector { path: ScopeStack { clear_stack: [], scopes: [<source>] }, excludes: [ScopeStack { clear_stack: [], scopes: [<comment>] }] }");

        let sels = ScopeSelectors::from_str(" -a.b|j.g").unwrap();
        assert_eq!(sels.selectors.len(), 2);
        let first_sel = &sels.selectors[0];
        assert_eq!(format!("{:?}", first_sel),
                   "ScopeSelector { path: ScopeStack { clear_stack: [], scopes: [] }, excludes: [ScopeStack { clear_stack: [], scopes: [<a.b>] }] }");
        let second_sel = &sels.selectors[1];
        assert_eq!(
            format!("{:?}", second_sel),
            "ScopeSelector { path: ScopeStack { clear_stack: [], scopes: [<j.g>] }, excludes: [] }"
        );
    }
    #[test]
    fn matching_works() {
        use crate::parsing::{MatchPower, ScopeStack};
        use std::str::FromStr;
        assert_eq!(
            ScopeSelectors::from_str("a.b, a e, e.f")
                .unwrap()
                .does_match(ScopeStack::from_str("a.b e.f").unwrap().as_slice()),
            Some(MatchPower(0o20u64 as f64))
        );
        assert_eq!(
            ScopeSelectors::from_str("a.b, a e.f, e.f")
                .unwrap()
                .does_match(ScopeStack::from_str("a.b e.f").unwrap().as_slice()),
            Some(MatchPower(0o21u64 as f64))
        );
        assert_eq!(
            ScopeSelectors::from_str("a.b, a e.f - c j, e.f")
                .unwrap()
                .does_match(ScopeStack::from_str("a.b c.d j e.f").unwrap().as_slice()),
            Some(MatchPower(0o2000u64 as f64))
        );
        assert_eq!(
            ScopeSelectors::from_str("a.b, a e.f - c j, e.f - a.b")
                .unwrap()
                .does_match(ScopeStack::from_str("a.b c.d j e.f").unwrap().as_slice()),
            Some(MatchPower(0o2u64 as f64))
        );
        assert_eq!(
            ScopeSelectors::from_str("a.b, a e.f - c k, e.f - a.b")
                .unwrap()
                .does_match(ScopeStack::from_str("a.b c.d j e.f").unwrap().as_slice()),
            Some(MatchPower(0o2001u64 as f64))
        );
        assert_eq!(
            ScopeSelectors::from_str("a.b|a e.f -d, e.f -a.b")
                .unwrap()
                .does_match(ScopeStack::from_str("a.b c.d e.f").unwrap().as_slice()),
            Some(MatchPower(0o201u64 as f64))
        );
    }

    #[test]
    fn empty_stack_matching_works() {
        use crate::parsing::{MatchPower, ScopeStack};
        use std::str::FromStr;
        assert_eq!(
            ScopeSelector::from_str(" - a.b")
                .unwrap()
                .does_match(ScopeStack::from_str("a.b c.d j e.f").unwrap().as_slice()),
            None
        );
        assert_eq!(
            ScopeSelector::from_str("")
                .unwrap()
                .does_match(ScopeStack::from_str("a.b c.d j e.f").unwrap().as_slice()),
            Some(MatchPower(0o1u64 as f64))
        );
        assert_eq!(
            ScopeSelector::from_str("")
                .unwrap()
                .does_match(ScopeStack::from_str("").unwrap().as_slice()),
            Some(MatchPower(0o1u64 as f64))
        );
        assert_eq!(
            ScopeSelector::from_str(" - a.b")
                .unwrap()
                .does_match(ScopeStack::from_str("").unwrap().as_slice()),
            Some(MatchPower(0o1u64 as f64))
        );
        assert_eq!(
            ScopeSelector::from_str("a.b - ")
                .unwrap()
                .does_match(ScopeStack::from_str("").unwrap().as_slice()),
            None
        );
        assert_eq!(
            ScopeSelector::from_str("a.b - ")
                .unwrap()
                .does_match(ScopeStack::from_str("a.b c.d j e.f").unwrap().as_slice()),
            None
        );
        assert_eq!(
            ScopeSelector::from_str(" - ")
                .unwrap()
                .does_match(ScopeStack::from_str("a.b c.d j e.f").unwrap().as_slice()),
            None
        );
        assert_eq!(
            ScopeSelector::from_str(" - a.b")
                .unwrap()
                .does_match(ScopeStack::from_str("a.b c.d j e.f").unwrap().as_slice()),
            None
        );
        assert_eq!(
            ScopeSelector::from_str(" - g.h")
                .unwrap()
                .does_match(ScopeStack::from_str("a.b c.d j e.f").unwrap().as_slice()),
            Some(MatchPower(0o1u64 as f64))
        );

        assert_eq!(
            ScopeSelector::from_str(" -a.b")
                .unwrap()
                .does_match(ScopeStack::from_str("a.b c.d j e.f").unwrap().as_slice()),
            None
        );
        assert_eq!(
            ScopeSelector::from_str("")
                .unwrap()
                .does_match(ScopeStack::from_str("a.b c.d j e.f").unwrap().as_slice()),
            Some(MatchPower(0o1u64 as f64))
        );
        assert_eq!(
            ScopeSelector::from_str(" -a.b")
                .unwrap()
                .does_match(ScopeStack::from_str("").unwrap().as_slice()),
            Some(MatchPower(0o1u64 as f64))
        );
        assert_eq!(
            ScopeSelector::from_str("a.b -")
                .unwrap()
                .does_match(ScopeStack::from_str("").unwrap().as_slice()),
            None
        );
        assert_eq!(
            ScopeSelector::from_str("a.b -")
                .unwrap()
                .does_match(ScopeStack::from_str("a.b c.d j e.f").unwrap().as_slice()),
            None
        );
        assert_eq!(
            ScopeSelector::from_str(" -")
                .unwrap()
                .does_match(ScopeStack::from_str("a.b c.d j e.f").unwrap().as_slice()),
            None
        );
        assert_eq!(
            ScopeSelector::from_str(" -a.b")
                .unwrap()
                .does_match(ScopeStack::from_str("a.b c.d j e.f").unwrap().as_slice()),
            None
        );
        assert_eq!(
            ScopeSelector::from_str(" -g.h")
                .unwrap()
                .does_match(ScopeStack::from_str("a.b c.d j e.f").unwrap().as_slice()),
            Some(MatchPower(0o1u64 as f64))
        );
    }

    #[test]
    fn multiple_excludes_matching_works() {
        use crate::parsing::{MatchPower, ScopeStack};
        use std::str::FromStr;
        assert_eq!(
            ScopeSelector::from_str(" - a.b - c.d")
                .unwrap()
                .does_match(ScopeStack::from_str("a.b c.d j e.f").unwrap().as_slice()),
            None
        );
        assert_eq!(
            ScopeSelector::from_str(" - a.b - c.d")
                .unwrap()
                .does_match(ScopeStack::from_str("").unwrap().as_slice()),
            Some(MatchPower(0o1u64 as f64))
        );
        assert_eq!(
            ScopeSelector::from_str("a.b - c.d -e.f")
                .unwrap()
                .does_match(ScopeStack::from_str("").unwrap().as_slice()),
            None
        );
        assert_eq!(
            ScopeSelector::from_str("a.b - c.d -")
                .unwrap()
                .does_match(ScopeStack::from_str("a.b c.d j e.f").unwrap().as_slice()),
            None
        );
        assert_eq!(
            ScopeSelector::from_str(" -g.h - h.i")
                .unwrap()
                .does_match(ScopeStack::from_str("a.b c.d j e.f").unwrap().as_slice()),
            Some(MatchPower(0o1u64 as f64))
        );
        assert_eq!(
            ScopeSelector::from_str("a.b")
                .unwrap()
                .does_match(ScopeStack::from_str("a.b c.d j e.f").unwrap().as_slice()),
            Some(MatchPower(0o2u64 as f64))
        );
        assert_eq!(
            ScopeSelector::from_str("a.b -g.h - h.i")
                .unwrap()
                .does_match(ScopeStack::from_str("a.b c.d j e.f").unwrap().as_slice()),
            Some(MatchPower(0o2u64 as f64))
        );
        assert_eq!(
            ScopeSelector::from_str("c.d")
                .unwrap()
                .does_match(ScopeStack::from_str("a.b c.d j e.f").unwrap().as_slice()),
            Some(MatchPower(0o20u64 as f64))
        );
        assert_eq!(
            ScopeSelector::from_str("c.d - j.g - h.i")
                .unwrap()
                .does_match(ScopeStack::from_str("a.b c.d j e.f").unwrap().as_slice()),
            Some(MatchPower(0o20u64 as f64))
        );
        assert_eq!(
            ScopeSelectors::from_str("j.g| -a.b")
                .unwrap()
                .does_match(ScopeStack::from_str("a.b c.d j e.f").unwrap().as_slice()),
            None
        );
        assert_eq!(
            ScopeSelectors::from_str(" -a.b|j.g")
                .unwrap()
                .does_match(ScopeStack::from_str("a.b c.d j e.f").unwrap().as_slice()),
            None
        );
        assert_eq!(
            ScopeSelectors::from_str(" -a.b,c.d - j.g - h.i")
                .unwrap()
                .does_match(ScopeStack::from_str("a.b c.d j e.f").unwrap().as_slice()),
            Some(MatchPower(0o20u64 as f64))
        );
        assert_eq!(
            ScopeSelectors::from_str(" -a.b, -d.c -f.e")
                .unwrap()
                .does_match(ScopeStack::from_str("a.b c.d j e.f").unwrap().as_slice()),
            Some(MatchPower(0o01u64 as f64))
        );
    }
}
