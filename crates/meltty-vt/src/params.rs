//! CSI/DCS parameter storage with colon sub-parameters.
//!
//! A control sequence such as `CSI 1 ; 38:2::255:128:0 m` carries a list of
//! *parameters* separated by `;`. Each parameter is a *group* of one or more
//! values separated by `:` (ITU T.416 sub-parameters). Every value is either
//! present (`255`) or missing (the empty slot in `38:2::255`), so handlers can
//! tell an explicit `0` from an omitted value where the default differs.
//!
//! Storage is fixed-size: at most [`MAX_PARAMS`] groups and [`MAX_VALUES`]
//! values in total. Anything beyond that is dropped (the sequence is still
//! dispatched with what fit) and numeric values saturate at `u16::MAX`.

use std::fmt;

/// Maximum number of parameters (`;`-separated groups) kept per sequence.
pub const MAX_PARAMS: usize = 32;

/// Maximum number of values (parameters plus sub-parameters) kept per
/// sequence.
pub const MAX_VALUES: usize = 64;

/// The parameters of one CSI or DCS sequence.
#[derive(Clone)]
pub struct Params {
    /// All values, flattened; missing values are stored as 0.
    values: [u16; MAX_VALUES],
    /// Bit `i` is set when `values[i]` was explicitly given.
    present: u64,
    /// `ends[g]` is one past the index of the last value of group `g`.
    ends: [u8; MAX_PARAMS],
    /// Number of finished groups.
    groups: u8,
    /// Number of stored values.
    len: u8,

    // Builder state for the value currently being parsed.
    /// A group is open (a digit, `:` or `;` has been seen since the last
    /// group ended, or a `;` promised another group).
    open: bool,
    /// The current value has at least one digit.
    cur_present: bool,
    /// The current value (saturating).
    cur: u16,
    /// Values or groups had to be dropped.
    truncated: bool,
}

impl Default for Params {
    fn default() -> Self {
        Params {
            values: [0; MAX_VALUES],
            present: 0,
            ends: [0; MAX_PARAMS],
            groups: 0,
            len: 0,
            open: false,
            cur_present: false,
            cur: 0,
            truncated: false,
        }
    }
}

impl Params {
    /// An empty parameter list.
    pub fn new() -> Params {
        Params::default()
    }

    /// Number of parameters (groups).
    pub fn len(&self) -> usize {
        self.groups as usize
    }

    /// `true` when the sequence had no parameters at all (`CSI m`).
    pub fn is_empty(&self) -> bool {
        self.groups == 0
    }

    /// `true` if parameters or sub-parameters beyond the storage limits were
    /// dropped.
    pub fn is_truncated(&self) -> bool {
        self.truncated
    }

    /// The parameter group at `index`.
    pub fn get(&self, index: usize) -> Option<Param<'_>> {
        if index >= self.len() {
            return None;
        }
        let start = if index == 0 {
            0
        } else {
            self.ends[index - 1] as usize
        };
        let end = self.ends[index] as usize;
        Some(Param {
            values: &self.values[start..end],
            present: self.present >> start,
        })
    }

    /// The first value of parameter `index`, or `None` if the parameter is
    /// absent or its value was omitted.
    pub fn value(&self, index: usize) -> Option<u16> {
        self.get(index).and_then(|p| p.first())
    }

    /// The first value of parameter `index`; `default` if absent or omitted.
    /// An explicit `0` is returned as `0`.
    pub fn value_or(&self, index: usize, default: u16) -> u16 {
        self.value(index).unwrap_or(default)
    }

    /// The first value of parameter `index`; `default` if absent, omitted or
    /// `0`. This is the ECMA-48 rule for counts and positions (`CSI 0 A`
    /// moves one line, like `CSI A`).
    pub fn value_nonzero_or(&self, index: usize, default: u16) -> u16 {
        match self.value(index) {
            Some(0) | None => default,
            Some(v) => v,
        }
    }

    /// Iterate over the parameter groups.
    pub fn iter(&self) -> ParamsIter<'_> {
        ParamsIter {
            params: self,
            index: 0,
        }
    }

    /// Reset to an empty list (called by the parser on sequence entry).
    pub(crate) fn clear(&mut self) {
        self.present = 0;
        self.groups = 0;
        self.len = 0;
        self.open = false;
        self.cur_present = false;
        self.cur = 0;
        self.truncated = false;
    }

    /// Feed an ASCII digit `0..=9`.
    #[inline]
    pub(crate) fn digit(&mut self, digit: u8) {
        self.open = true;
        self.cur_present = true;
        self.cur = self.cur.saturating_mul(10).saturating_add(u16::from(digit));
    }

    /// Feed a `:` (sub-parameter separator).
    #[inline]
    pub(crate) fn colon(&mut self) {
        self.open = true;
        self.push_value();
    }

    /// Feed a `;` (parameter separator). A `;` always promises another
    /// parameter, so `CSI 5 ; H` has two parameters, the second omitted.
    #[inline]
    pub(crate) fn semicolon(&mut self) {
        self.push_value();
        self.end_group();
        self.open = true;
    }

    /// Finish the last group at the end of the sequence.
    #[inline]
    pub(crate) fn finish(&mut self) {
        if self.open {
            self.push_value();
            self.end_group();
            self.open = false;
        }
    }

    fn push_value(&mut self) {
        let len = self.len as usize;
        if len < MAX_VALUES && (self.groups as usize) < MAX_PARAMS {
            self.values[len] = self.cur;
            if self.cur_present {
                self.present |= 1 << len;
            }
            self.len += 1;
        } else {
            self.truncated = true;
        }
        self.cur = 0;
        self.cur_present = false;
    }

    fn end_group(&mut self) {
        let groups = self.groups as usize;
        if groups >= MAX_PARAMS {
            self.truncated = true;
            return;
        }
        let start = if groups == 0 {
            0
        } else {
            self.ends[groups - 1]
        };
        if self.len == start {
            // Every value of this group was dropped for lack of space.
            self.truncated = true;
            return;
        }
        self.ends[groups] = self.len;
        self.groups += 1;
    }
}

impl fmt::Debug for Params {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

impl PartialEq for Params {
    fn eq(&self, other: &Params) -> bool {
        self.len() == other.len() && self.iter().zip(other.iter()).all(|(a, b)| a == b)
    }
}

impl Eq for Params {}

/// One parameter: its value followed by any sub-parameters.
#[derive(Clone, Copy)]
pub struct Param<'a> {
    values: &'a [u16],
    /// Presence bits, bit 0 for `values[0]`.
    present: u64,
}

impl<'a> Param<'a> {
    /// Number of values (1 + number of sub-parameters). Never 0.
    pub fn len(&self) -> usize {
        self.values.len()
    }

    /// Always `false`: a parameter has at least one (possibly omitted) value.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// Value `index` (0 = the parameter itself, 1.. = sub-parameters), or
    /// `None` if out of range or omitted.
    pub fn get(&self, index: usize) -> Option<u16> {
        if index < self.values.len() && self.present & (1 << index) != 0 {
            Some(self.values[index])
        } else {
            None
        }
    }

    /// The parameter value itself, `None` if omitted.
    pub fn first(&self) -> Option<u16> {
        self.get(0)
    }

    /// `true` if the parameter has `:`-separated sub-parameters.
    pub fn has_subparams(&self) -> bool {
        self.values.len() > 1
    }

    /// All values (parameter, then sub-parameters); omitted ones are `None`.
    pub fn iter(&self) -> impl Iterator<Item = Option<u16>> + 'a {
        let values = self.values;
        let present = self.present;
        values
            .iter()
            .enumerate()
            .map(move |(i, &v)| (present & (1 << i) != 0).then_some(v))
    }
}

impl fmt::Debug for Param<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut first = true;
        for v in self.iter() {
            if !first {
                f.write_str(":")?;
            }
            first = false;
            if let Some(v) = v {
                write!(f, "{v}")?;
            }
        }
        Ok(())
    }
}

impl PartialEq for Param<'_> {
    fn eq(&self, other: &Param<'_>) -> bool {
        self.len() == other.len() && self.iter().eq(other.iter())
    }
}

impl Eq for Param<'_> {}

/// Iterator over the parameter groups of a [`Params`].
#[derive(Clone)]
pub struct ParamsIter<'a> {
    params: &'a Params,
    index: usize,
}

impl<'a> Iterator for ParamsIter<'a> {
    type Item = Param<'a>;

    fn next(&mut self) -> Option<Param<'a>> {
        let p = self.params.get(self.index)?;
        self.index += 1;
        Some(p)
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        let n = self.params.len() - self.index;
        (n, Some(n))
    }
}

impl ExactSizeIterator for ParamsIter<'_> {}

impl<'a> IntoIterator for &'a Params {
    type Item = Param<'a>;
    type IntoIter = ParamsIter<'a>;

    fn into_iter(self) -> ParamsIter<'a> {
        self.iter()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Build params from the textual parameter bytes of a sequence.
    fn parse(s: &str) -> Params {
        let mut p = Params::new();
        for b in s.bytes() {
            match b {
                b'0'..=b'9' => p.digit(b - b'0'),
                b':' => p.colon(),
                b';' => p.semicolon(),
                _ => panic!("bad test input"),
            }
        }
        p.finish();
        p
    }

    fn groups(p: &Params) -> Vec<Vec<Option<u16>>> {
        p.iter().map(|g| g.iter().collect()).collect()
    }

    #[test]
    fn empty() {
        let p = parse("");
        assert!(p.is_empty());
        assert_eq!(p.value(0), None);
        assert_eq!(p.value_or(0, 7), 7);
    }

    #[test]
    fn single_and_multiple() {
        assert_eq!(groups(&parse("5")), vec![vec![Some(5)]]);
        assert_eq!(
            groups(&parse("1;22;333")),
            vec![vec![Some(1)], vec![Some(22)], vec![Some(333)]]
        );
    }

    #[test]
    fn omitted_values_are_distinguishable_from_zero() {
        let p = parse(";5");
        assert_eq!(groups(&p), vec![vec![None], vec![Some(5)]]);
        assert_eq!(p.value(0), None);
        assert_eq!(p.value_or(0, 1), 1);

        let p = parse("0;5");
        assert_eq!(p.value(0), Some(0));
        assert_eq!(p.value_or(0, 1), 0);
        assert_eq!(p.value_nonzero_or(0, 1), 1);
    }

    #[test]
    fn trailing_semicolon_adds_omitted_param() {
        assert_eq!(groups(&parse("5;")), vec![vec![Some(5)], vec![None]]);
        assert_eq!(groups(&parse(";")), vec![vec![None], vec![None]]);
    }

    #[test]
    fn colon_subparams() {
        let p = parse("38:2::255:128:0");
        assert_eq!(
            groups(&p),
            vec![vec![Some(38), Some(2), None, Some(255), Some(128), Some(0)]]
        );
        let g = p.get(0).unwrap();
        assert!(g.has_subparams());
        assert_eq!(g.get(2), None);
        assert_eq!(g.get(3), Some(255));
        assert_eq!(g.get(9), None);

        assert_eq!(
            groups(&parse("4:3;58:5:12")),
            vec![vec![Some(4), Some(3)], vec![Some(58), Some(5), Some(12)]]
        );
    }

    #[test]
    fn values_saturate() {
        let p = parse("99999999999;65535;65536");
        assert_eq!(p.value(0), Some(u16::MAX));
        assert_eq!(p.value(1), Some(65535));
        assert_eq!(p.value(2), Some(u16::MAX));
    }

    #[test]
    fn too_many_params_are_dropped() {
        let s: Vec<String> = (0..100).map(|i| i.to_string()).collect();
        let p = parse(&s.join(";"));
        assert_eq!(p.len(), MAX_PARAMS);
        assert!(p.is_truncated());
        for i in 0..MAX_PARAMS {
            assert_eq!(p.value(i), Some(i as u16));
        }
    }

    #[test]
    fn too_many_values_are_dropped() {
        let s: Vec<String> = (0..100).map(|i| i.to_string()).collect();
        let p = parse(&s.join(":"));
        assert_eq!(p.len(), 1);
        assert!(p.is_truncated());
        let g = p.get(0).unwrap();
        assert_eq!(g.len(), MAX_VALUES);
        assert_eq!(g.get(MAX_VALUES - 1), Some(MAX_VALUES as u16 - 1));
    }

    #[test]
    fn at_least_32_params_fit() {
        let s: Vec<String> = (1..=32).map(|i| i.to_string()).collect();
        let p = parse(&s.join(";"));
        assert_eq!(p.len(), 32);
        assert!(!p.is_truncated());
    }

    #[test]
    fn clear_resets_everything() {
        let mut p = parse("1:2;3");
        p.clear();
        p.finish();
        assert!(p.is_empty());
        assert!(!p.is_truncated());
    }

    #[test]
    fn debug_format() {
        assert_eq!(format!("{:?}", parse("1;38:2::1:2:3")), "[1, 38:2::1:2:3]");
    }
}
