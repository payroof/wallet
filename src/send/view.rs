//! What a host shows of the sources: filtered, sorted, paged rows with the decision that
//! applies to each, and the totals. The filtering lives here so that hosts only draw it.
use super::found::{Choices, Found};
use super::plan::{Plan, Skip};
use crate::screening::{Level, Reason};
use num_bigint::BigUint;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Which rows to show. Every field narrows the result.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Filter {
    /// Only this risk level.
    pub risk: Option<Level>,
    /// Only balances of at least this many atomic units.
    pub min_amount: Option<String>,
    /// Only balances of at most this many atomic units.
    pub max_amount: Option<String>,
    /// Only rows that may (or may not) be used.
    pub included: Option<bool>,
    /// Only the account's own addresses (`true`) or only payment addresses (`false`).
    pub own: Option<bool>,
    /// Only addresses containing this text.
    pub search: Option<String>,
    /// Largest balance first when `true`, reading order otherwise.
    pub largest_first: bool,
    /// Rows to skip.
    pub offset: usize,
    /// Rows to return; zero means all.
    pub limit: usize,
}

/// One source as a list shows it.
#[derive(Clone, Debug, Serialize)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "independent facts a host draws one by one, serialized as they are"
)]
pub struct Row {
    /// Derivation path of the address.
    pub path: String,
    /// The address.
    pub address: String,
    /// Whether it is one of the account's own addresses.
    pub own: bool,
    /// Atomic units of the asset held.
    pub balance: String,
    /// Atomic units of the network's coin held.
    pub native: String,
    /// The worst finding.
    pub risk: Level,
    /// Everything screening found, informational notes included.
    pub reasons: Vec<Reason>,
    /// Whether the user may include it despite the risk.
    pub overridable: bool,
    /// Whether it may be used (not excluded, not held back).
    pub included: bool,
    /// Whether the user decided it (otherwise screening did).
    pub decided: bool,
    /// Whether the current plan sends from it.
    pub planned: bool,
    /// Why the current plan leaves it out, when it does.
    pub skipped: Option<Skip>,
    /// Whether the payers of the whole balance are known; `null` for the account's own
    /// addresses. `false` is "not checked": never to be shown as clean.
    pub payer_checked: Option<bool>,
}

/// Totals over everything read, not just the page.
#[derive(Clone, Debug, Default, Serialize)]
pub struct Summary {
    /// Sources read.
    pub sources: usize,
    /// Sources that may be used.
    pub included: usize,
    /// Sources by risk level.
    pub by_risk: BTreeMap<String, usize>,
    /// Atomic units in the sources that may be used.
    pub selected: String,
    /// Atomic units in all sources read.
    pub total: String,
}

/// A page of rows and the totals.
#[derive(Clone, Debug, Serialize)]
pub struct View {
    /// Rows matching the filter, in the page asked for.
    pub rows: Vec<Row>,
    /// Rows matching the filter, all pages.
    pub matching: usize,
    /// Totals.
    pub summary: Summary,
}

/// An address that can pay gas for others.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Payer {
    /// Derivation path of the address.
    pub path: String,
    /// The address.
    pub address: String,
    /// Whether it is one of the account's own addresses.
    pub own: bool,
    /// Atomic units of the network's coin held.
    pub native: String,
}

impl Payer {
    pub(super) fn of(found: &Found) -> Self {
        Self {
            path: found.path.clone(),
            address: found.address.clone(),
            own: found.own,
            native: found.native.to_string(),
        }
    }
}

fn rows<'a>(
    found: &'a [Found],
    choices: &'a Choices,
    plan: Option<&'a Plan>,
) -> impl Iterator<Item = Row> + 'a {
    found.iter().map(move |f| Row {
        path: f.path.clone(),
        address: f.address.clone(),
        own: f.own,
        balance: f.balance.to_string(),
        native: f.native.to_string(),
        risk: f.verdict.level,
        reasons: f.verdict.reasons.clone(),
        overridable: f.verdict.overridable,
        payer_checked: f.payer_checked(),
        included: choices.check(f).is_ok(),
        decided: choices.decision(&f.path).is_some(),
        planned: plan.is_some_and(|p| p.sources.iter().any(|s| s.path == f.path)),
        skipped: plan.and_then(|p| {
            p.skipped
                .iter()
                .find(|s| s.path == f.path)
                .map(|s| s.reason)
        }),
    })
}

fn bound(text: Option<&str>) -> anyhow::Result<Option<BigUint>> {
    text.map(crate::assets::atomic).transpose()
}

impl Filter {
    fn matches(&self, row: &Row, min: Option<&BigUint>, max: Option<&BigUint>) -> bool {
        let balance = row.balance.parse::<BigUint>().unwrap_or_default();
        self.risk.is_none_or(|r| r == row.risk)
            && min.is_none_or(|m| balance >= *m)
            && max.is_none_or(|m| balance <= *m)
            && self.included.is_none_or(|i| i == row.included)
            && self.own.is_none_or(|o| o == row.own)
            && self
                .search
                .as_ref()
                .is_none_or(|s| row.address.contains(&s.to_ascii_lowercase()))
    }
}

/// The paths of the sources matching `filter`: what "select all shown" acts on.
pub fn matching(
    found: &[Found],
    choices: &Choices,
    filter: &Filter,
) -> anyhow::Result<Vec<String>> {
    let (min, max) = (
        bound(filter.min_amount.as_deref())?,
        bound(filter.max_amount.as_deref())?,
    );
    Ok(rows(found, choices, None)
        .filter(|row| filter.matches(row, min.as_ref(), max.as_ref()))
        .map(|row| row.path)
        .collect())
}

/// The page of rows asked for, with the totals.
pub fn view(
    found: &[Found],
    choices: &Choices,
    plan: Option<&Plan>,
    filter: &Filter,
) -> anyhow::Result<View> {
    let (min, max) = (
        bound(filter.min_amount.as_deref())?,
        bound(filter.max_amount.as_deref())?,
    );
    let mut summary = Summary::default();
    let (mut selected, mut total) = (BigUint::default(), BigUint::default());
    let mut shown: Vec<Row> = Vec::new();
    for row in rows(found, choices, plan) {
        summary.sources += 1;
        let balance = row.balance.parse::<BigUint>().unwrap_or_default();
        let risk = serde_json::to_value(row.risk)?;
        *summary
            .by_risk
            .entry(risk.as_str().unwrap_or_default().to_string())
            .or_default() += 1;
        total += &balance;
        if row.included {
            summary.included += 1;
            selected += &balance;
        }
        if filter.matches(&row, min.as_ref(), max.as_ref()) {
            shown.push(row);
        }
    }
    summary.selected = selected.to_string();
    summary.total = total.to_string();
    if filter.largest_first {
        shown.sort_by(|a, b| {
            let key = |r: &Row| r.balance.parse::<BigUint>().unwrap_or_default();
            key(b).cmp(&key(a)).then_with(|| a.path.cmp(&b.path))
        });
    }
    let matching = shown.len();
    let page = shown.into_iter().skip(filter.offset);
    let rows = if filter.limit == 0 {
        page.collect()
    } else {
        page.take(filter.limit).collect()
    };
    Ok(View {
        rows,
        matching,
        summary,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::screening::{Code, Verdict};

    fn found(index: u32, balance: u64, risky: bool, own: bool) -> Found {
        Found {
            path: format!("m/44'/60'/0'/1/{index}"),
            address: format!("0x{index:040x}"),
            own,
            native: BigUint::default(),
            balance: BigUint::from(balance),
            verdict: if risky {
                Verdict::from_reasons(vec![Reason {
                    code: Code::OtherIssuerBlacklisted,
                    level: Level::Flagged,
                    address: "0x1".into(),
                    source: "t".into(),
                }])
            } else {
                Verdict::clean()
            },
            paid: None,
            gas: None,
        }
    }

    #[test]
    fn filters_sorting_paging_and_totals() {
        let rows = [
            found(1, 5, false, true),
            found(2, 50, true, false),
            found(3, 9, false, false),
        ];
        let mut choices = Choices::default();
        let all = view(&rows, &choices, None, &Filter::default()).unwrap();
        assert_eq!(all.matching, 3);
        assert_eq!(all.summary.sources, 3);
        // The flagged source is held back by default.
        assert_eq!(all.summary.included, 2);
        assert_eq!(all.summary.selected, "14");
        assert_eq!(all.summary.total, "64");
        assert_eq!(all.summary.by_risk["flagged"], 1);

        let largest = Filter {
            largest_first: true,
            ..Filter::default()
        };
        let v = view(&rows, &choices, None, &largest).unwrap();
        let balances: Vec<_> = v.rows.iter().map(|r| r.balance.as_str()).collect();
        assert_eq!(balances, ["50", "9", "5"]);
        let page = Filter {
            offset: 1,
            limit: 1,
            ..largest
        };
        assert_eq!(
            view(&rows, &choices, None, &page).unwrap().rows[0].balance,
            "9"
        );
        let count = |filter: Filter| view(&rows, &choices, None, &filter).unwrap().matching;
        assert_eq!(
            count(Filter {
                risk: Some(Level::Flagged),
                ..Filter::default()
            }),
            1
        );
        assert_eq!(
            count(Filter {
                min_amount: Some("9".into()),
                max_amount: Some("60".into()),
                ..Filter::default()
            }),
            2
        );
        assert_eq!(
            count(Filter {
                search: Some("0002".into()),
                ..Filter::default()
            }),
            1
        );
        assert_eq!(
            count(Filter {
                own: Some(true),
                ..Filter::default()
            }),
            1
        );

        // The user overrides the flagged one and drops another.
        choices.set(&rows[1].path, Some(true));
        choices.set(&rows[2].path, Some(false));
        let v = view(
            &rows,
            &choices,
            None,
            &Filter {
                included: Some(true),
                ..Filter::default()
            },
        )
        .unwrap();
        assert_eq!(v.matching, 2);
        assert!(v.rows.iter().all(|r| r.included && r.path != rows[2].path));
        let flagged = matching(
            &rows,
            &choices,
            &Filter {
                risk: Some(Level::Flagged),
                ..Filter::default()
            },
        )
        .unwrap();
        assert_eq!(flagged, [rows[1].path.clone()]);
        assert!(
            view(
                &rows,
                &choices,
                None,
                &Filter {
                    min_amount: Some("x".into()),
                    ..Filter::default()
                }
            )
            .is_err()
        );
    }

    #[test]
    fn frozen_sources_can_never_be_included() {
        let mut frozen = found(1, 5, false, false);
        frozen.verdict = Verdict::from_reasons(vec![Reason {
            code: Code::ReceiverFrozen,
            level: Level::Blocked,
            address: "0x1".into(),
            source: "t".into(),
        }]);
        let mut choices = Choices::default();
        assert_eq!(choices.check(&frozen), Err(Skip::Risk));
        choices.set(&frozen.path, Some(true));
        assert_eq!(choices.check(&frozen), Err(Skip::Risk));
        choices.set(&frozen.path, None);
        assert_eq!(choices.decision(&frozen.path), None);
    }
}
