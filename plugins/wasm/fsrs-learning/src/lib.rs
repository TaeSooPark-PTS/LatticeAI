#[derive(Debug, Clone, Copy)]
pub struct Review {
    pub day: u32,
    pub grade: u8,
}
pub struct Schedule {
    pub stability: f64,
    pub difficulty: f64,
    pub due: u32,
}
pub fn schedule(history: &[Review], retention: f64) -> Option<Schedule> {
    if !(0.0..1.0).contains(&retention) || retention == 0. {
        return None;
    }
    let w: [f64; 19] = [
        0.40255, 1.18385, 3.173, 15.69105, 7.1949, 0.5345, 1.4604, 0.0046, 1.54575, 0.1192,
        1.01925, 1.9395, 0.11, 0.29605, 2.2698, 0.2315, 2.9898, 0.51655, 0.6621,
    ];
    let init = |g: f64| w[4] - (w[5] * (g - 1.)).exp() + 1.;
    let mut s = 0.;
    let mut d = 0.;
    let mut day = 0;
    for (i, r) in history.iter().enumerate() {
        if !(1..=4).contains(&r.grade) {
            return None;
        }
        let g = f64::from(r.grade);
        let t = f64::from(r.day.checked_sub(day)?);
        day = r.day;
        if i == 0 {
            s = w[usize::from(r.grade) - 1];
            d = init(g).clamp(1., 10.);
            continue;
        }
        let recall = (1. + 19. / 81. * t / s).powf(-0.5);
        s = if t == 0. {
            s * (w[17] * (g - 3. + w[18])).exp()
        } else if r.grade == 1 {
            (w[11] * d.powf(-w[12]) * ((s + 1.).powf(w[13]) - 1.) * (w[14] * (1. - recall)).exp())
                .min(s)
        } else {
            let weight = match r.grade {
                2 => w[15],
                4 => w[16],
                _ => 1.,
            };
            s * (1.
                + w[8].exp()
                    * (11. - d)
                    * s.powf(-w[9])
                    * (w[10] * (1. - recall)).exp_m1()
                    * weight)
        };
        d = (w[7] * init(4.) + (1. - w[7]) * (d - w[6] * (g - 3.) * (10. - d) / 9.)).clamp(1., 10.);
        if !s.is_finite() || s <= 0. {
            return None;
        }
    }
    if history.is_empty() {
        return None;
    }
    let interval = (s * 81. / 19. * (retention.powi(-2) - 1.)).round().max(1.);
    if interval > u32::MAX as f64 {
        return None;
    }
    Some(Schedule {
        stability: s,
        difficulty: d,
        due: day.checked_add(interval as u32)?,
    })
}
pub struct Draft<'a> {
    pub question: String,
    pub answer: &'a str,
    pub evidence: &'a str,
}
pub fn draft<'a>(gap: &str, correction: &'a str, source: &'a str) -> Option<Draft<'a>> {
    (!gap.trim().is_empty() && !correction.trim().is_empty() && !source.trim().is_empty()).then(
        || Draft {
            question: format!("What resolves {gap}?"),
            answer: correction,
            evidence: source,
        },
    )
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn behavior() {
        let r = Review { day: 1, grade: 3 };
        let s = schedule(&[r], 0.9).unwrap();
        assert_eq!(s.due, 4);
        assert!(schedule(&[r, r], 0.9).unwrap().stability > s.stability);
        assert!(schedule(&[r, Review { day: 0, grade: 1 }], 0.9).is_none());
    }
}

pub struct Card<'a> {
    pub draft: Draft<'a>,
    history: Vec<Review>,
}
impl<'a> Draft<'a> {
    pub fn approve(self, owner: &str, actor: &str) -> Option<Card<'a>> {
        (!owner.trim().is_empty() && owner == actor).then_some(Card {
            draft: self,
            history: vec![],
        })
    }
}
impl Card<'_> {
    pub fn review(
        &mut self,
        r: Review,
        retention: f64,
        persist: impl FnOnce(&[Review]) -> bool,
    ) -> Option<Schedule> {
        let mut next = self.history.clone();
        next.push(r);
        let result = schedule(&next, retention)?;
        if !persist(&next) {
            return None;
        }
        self.history = next;
        Some(result)
    }
}
#[test]
fn approved() {
    let make = || draft("gap", "answer", "ref").unwrap();
    assert!(make().approve("a", "b").is_none());
    let mut card = make().approve("a", "a").unwrap();
    let r = Review { day: 1, grade: 3 };
    assert!(card.review(r, 0.9, |_| false).is_none());
    assert_eq!(card.review(r, 0.9, |h| h.len() == 1).unwrap().due, 4);
}
