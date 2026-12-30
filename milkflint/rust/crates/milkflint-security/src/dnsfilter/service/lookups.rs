//! What was looked up: the hours' counts, the busiest names and devices, and
//! the last lookups.

use std::collections::BTreeMap;
use std::future::Future;

use mfdns_ctl::{Request, Response};
use milkflint_sys::Runner;
use serde_json::{Value, json};

use super::{LEASES, ODHCPD_LEASES, Plugin, refused};
use crate::apps::Catalog;
use crate::dnsfilter::devices::{self, Devices};
use crate::dnsfilter::wire::{RecentArgs, TopArgs};
use crate::dnsfilter::{model, policies};

impl<R: Runner + 'static> Plugin<R> {
    /// `hours`: the last day's counters, an hour each, and its counts of
    /// each five minutes (`five_minutes`: now, how long each lasts, and
    /// every one since the front started; absent if the front gives none).
    pub async fn hours(&self) -> Value {
        let names = self.index_lists();
        let Some(Response::Hours { now_secs, hours }) = self.ask(&Request::Hours).await else {
            return refused("not_running");
        };
        let hours: Vec<Value> = hours
            .iter()
            .map(|h| {
                let by_list: Vec<Value> = h
                    .by_list
                    .iter()
                    .map(|(n, count)| json!({ "list": names.get(usize::from(*n)), "count": count }))
                    .collect();
                json!({
                    "number": h.number, "asked": h.asked, "blocked": h.blocked,
                    "forwarded": h.forwarded, "failed": h.failed, "took": h.took,
                    "by_list": by_list,
                })
            })
            .collect();
        let five_minutes = match self.ask(&Request::FiveMinutes).await {
            Some(Response::FiveMinutes {
                now_secs: at,
                secs,
                first,
                counts,
            }) => {
                let slots: Vec<Value> = counts
                    .iter()
                    .enumerate()
                    .map(|(n, counted)| {
                        let number = first.saturating_add(u64::try_from(n).unwrap_or(u64::MAX));
                        json!({ "number": number, "asked": counted.asked, "blocked": counted.blocked })
                    })
                    .collect();
                Some(json!({ "now": at, "secs": secs, "slots": slots }))
            }
            _ => None,
        };
        let mut answer = json!({
            "now": now_secs, "hours": hours,
            "bounds_us": mfdns_stats::TOOK_BOUNDS_MICROS,
        });
        if let (Some(five), Some(fields)) = (five_minutes, answer.as_object_mut()) {
            drop(fields.insert("five_minutes".to_owned(), five));
        }
        answer
    }

    /// The devices behind the addresses that ask, as the router knows them
    /// now: the neighbour table, the DHCP leases (dnsmasq's, odhcpd's) and
    /// the names given on All devices. One read of each, however many rows.
    fn devices(&self) -> Devices {
        let dhcp = self.env.uci("dhcp");
        let odhcpd = dhcp
            .as_ref()
            .and_then(|p| p.of_type("odhcpd").next())
            .and_then(|(_, s)| s.get_str("leasefile"))
            .filter(|f| f.starts_with('/'))
            .unwrap_or(ODHCPD_LEASES)
            .to_owned();
        Devices::new(
            &(self.neighbours)(),
            &self.env.root.read_or_empty(LEASES),
            &self.env.root.read_or_empty(odhcpd),
            dhcp.as_ref(),
        )
    }

    /// `top`: the busiest blocked or allowed names, or devices: a device's
    /// addresses (IPv4 and IPv6) added up as one row, under its name, its
    /// key the address it goes by (`devices`), with its MAC and the
    /// addresses it asked from.
    pub async fn top(&self, args: TopArgs) -> Value {
        let Some(list) = model::top_list(args.list.as_deref()) else {
            return refused("list");
        };
        let Some(Response::Top(entries)) = self.ask(&Request::Top(list)).await else {
            return refused("not_running");
        };
        if list == mfdns_ctl::TopList::Devices {
            let counted = entries.iter().filter_map(|e| {
                let octets: [u8; 16] = e.key.as_slice().try_into().ok()?;
                Some((devices::address(octets), e.count, e.over, e.extra))
            });
            return json!({ "rows": self.devices().busiest(counted) });
        }
        // a name comes once for each half of the day: added up
        let mut sums: BTreeMap<String, (u32, u32, u32)> = BTreeMap::new();
        for e in &entries {
            let sum = sums
                .entry(String::from_utf8_lossy(&e.key).into_owned())
                .or_default();
            *sum = (
                sum.0.saturating_add(e.count),
                sum.1.saturating_add(e.over),
                sum.2.saturating_add(e.extra),
            );
        }
        let mut rows: Vec<Value> = sums
            .into_iter()
            .map(|(key, (count, over, extra))| {
                json!({ "key": key, "name": null, "count": count, "over": over, "blocked": extra })
            })
            .collect();
        rows.sort_by_key(|r| core::cmp::Reverse(r["count"].as_u64().unwrap_or(0)));
        json!({ "rows": rows })
    }

    /// `recent`: the `newest` of the last lookups (1 to all the front
    /// keeps), newest first, each device by its name (else the address it
    /// goes by: `devices`); how many it keeps, and whether there are more
    /// than these.
    pub async fn recent(&self, args: RecentArgs) -> Value {
        let Some(wanted) = args
            .newest
            .and_then(|w| usize::try_from(w).ok())
            .filter(|w| (1..=mfdns_stats::RECENT).contains(w))
        else {
            return refused("newest");
        };
        let page = |skip: usize| async move {
            let skip = u32::try_from(skip).unwrap_or(u32::MAX);
            match self.ask(&Request::Recent { skip }).await {
                Some(Response::Recent { rows, more }) => Some((rows, more == mfdns_ctl::Flag::On)),
                _ => None,
            }
        };
        let Some((rows, kept)) = newest(wanted, mfdns_stats::RECENT, page).await else {
            return refused("not_running");
        };
        // the front's clock, which the rows' times count on: the page needs
        // it to place them, and asking for it here spares it a read of the
        // hours
        let now = match self.ask(&Request::Ping).await {
            Some(Response::Status(status)) => Some(status.uptime_secs),
            _ => None,
        };
        let who = self.devices();
        let lists = self.index_lists();
        let catalog = Catalog::load(&self.env.root);
        let groups: Vec<(u32, String)> = self
            .env
            .groups()
            .into_iter()
            .map(|g| (policies::tag(&g.id), g.id))
            .collect();
        let more = kept > rows.len();
        let rows: Vec<Value> = rows
            .iter()
            .map(|r| {
                // a list's place, or for a blocked app its place in the
                // catalogue
                let (by, apps) = if r.outcome == mfdns_ctl::Outcome::App {
                    (Vec::new(), catalog.ids(r.lists))
                } else {
                    (named(&lists, r.lists), Vec::new())
                };
                let mut row = json!({
                    "at": r.at_secs, "device": who.label(devices::address(r.device)),
                    "name": String::from_utf8_lossy(&r.name), "type": r.kind,
                    "outcome": format!("{:?}", r.outcome).to_lowercase(),
                    "lists": by, "took_us": r.took_micros,
                });
                if !apps.is_empty()
                    && let Some(fields) = row.as_object_mut()
                {
                    drop(fields.insert("apps".to_owned(), json!(apps)));
                }
                // whose choice decided it, when not everyone's
                let theirs = groups.iter().find(|(tag, _)| *tag == r.profile);
                if let (Some((_, id)), Some(fields)) = (theirs, row.as_object_mut()) {
                    drop(fields.insert("group".to_owned(), json!(id)));
                }
                row
            })
            .collect();
        let mut answer = json!({ "rows": rows, "kept": kept, "more": more });
        if let (Some(now), Some(fields)) = (now, answer.as_object_mut()) {
            drop(fields.insert("now".to_owned(), json!(now)));
        }
        answer
    }
}

/// The newest `n` of the last lookups, newest first, and how many the front
/// keeps, from `page`: the front's `Recent`, rows oldest first from a skip, a
/// page at a time, and whether more follow.
///
/// The front doesn't say how many it keeps. The end is looked for where it
/// is with all `full` kept, going back twice as far each time nothing is
/// there: a busy router's front keeps them all, and one page answers. Then
/// only the pages that hold the newest `n` are asked for.
pub(super) async fn newest<T, F, Fut>(n: usize, full: usize, mut page: F) -> Option<(Vec<T>, usize)>
where
    F: FnMut(usize) -> Fut,
    Fut: Future<Output = Option<(Vec<T>, bool)>>,
{
    let mut from = full.saturating_sub(n);
    let mut back = n.max(1);
    // the rows from `from` to the end
    let mut tail = loop {
        let (mut rows, mut more) = page(from).await?;
        if rows.is_empty() && from > 0 {
            from = from.saturating_sub(back);
            back = back.saturating_mul(2);
            continue;
        }
        // more kept past this page: read on to the end
        while more {
            let (next, then) = page(from.saturating_add(rows.len())).await?;
            if next.is_empty() {
                break;
            }
            rows.extend(next);
            more = then;
        }
        break rows;
    };
    let end = from.saturating_add(tail.len());
    let start = end.saturating_sub(n);
    if start >= from {
        drop(tail.drain(..start.saturating_sub(from)));
    } else {
        // the newest `n` begin before `from`: the pages from `start` up to it
        let mut head: Vec<T> = Vec::new();
        while start.saturating_add(head.len()) < from {
            let (rows, _) = page(start.saturating_add(head.len())).await?;
            if rows.is_empty() {
                break;
            }
            let want = from.saturating_sub(start).saturating_sub(head.len());
            head.extend(rows.into_iter().take(want));
        }
        head.append(&mut tail);
        tail = head;
    }
    tail.reverse();
    Some((tail, end))
}

/// The names of the lists whose bits are set, by their places in the index.
fn named(lists: &[String], mut bits: u64) -> Vec<&String> {
    let mut by = Vec::new();
    while bits != 0 {
        by.extend(lists.get(usize::try_from(bits.trailing_zeros()).unwrap_or(64)));
        bits &= bits.wrapping_sub(1);
    }
    by
}
