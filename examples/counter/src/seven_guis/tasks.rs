use std::time::{Duration, Instant};

use glory::prelude::*;
use glory::render::{Event, EventKind, PlotPointerPhase};
use glory::style::{Length, Position};
use glory::ui::events::{activate, value_changed};
use glory::ui::{Button, Input, IntoChildren};

pub(crate) fn section(scope: &Scope, title: &str, content: impl IntoChildren) -> glory::ui::Result {
    col()
        .class("task")
        .fill(text().class("task-title").content(title.to_owned()))
        .fill(content)
        .build(scope)
}

pub(crate) fn action(label: impl Into<Vary<String>>, mut f: impl FnMut() + 'static) -> Button {
    button().label(label).on(activate, move |_| f())
}

pub(crate) fn field(
    label: &str,
    value: impl Into<Vary<String>>,
    mut on_edit: impl FnMut(String) + 'static,
) -> Input {
    input()
        .name(label.to_owned())
        .value(value)
        .on(value_changed, move |event| {
            if let Event::ValueChanged { value, .. } = event {
                on_edit(value);
            }
        })
}

pub(crate) fn counter(scope: &Scope) -> glory::ui::Result {
    let value = scope.cage(0u64);
    section(
        scope,
        "Counter",
        row().fill((
            text().content(value.map(|n| n.to_string())),
            action("Count", move || value.revise(|n| *n = n.saturating_add(1))),
        )),
    )
}

pub(crate) fn temperature(scope: &Scope) -> glory::ui::Result {
    let celsius = scope.cage("0".to_owned());
    let fahrenheit = scope.cage("32".to_owned());
    section(
        scope,
        "Temperature Converter",
        row().fill((
            field("Celsius", celsius, move |value| {
                if let Ok(n) = value.parse::<f64>() {
                    fahrenheit.revise(|value| *value = format!("{:.2}", n * 1.8 + 32.));
                }
                celsius.revise(|current| *current = value);
            }),
            text().content("°C ="),
            field("Fahrenheit", fahrenheit, move |value| {
                if let Ok(n) = value.parse::<f64>() {
                    celsius.revise(|value| *value = format!("{:.2}", (n - 32.) / 1.8));
                }
                fahrenheit.revise(|current| *current = value);
            }),
            text().content("°F"),
        )),
    )
}

fn date(value: &str) -> Option<(u32, u32, u32)> {
    let mut parts = value.split('.');
    let day: u32 = parts.next()?.parse().ok()?;
    let month: u32 = parts.next()?.parse().ok()?;
    let year: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    let max = match month {
        4 | 6 | 9 | 11 => 30,
        2 if year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)) => {
            29
        }
        2 => 28,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return None,
    };
    (1..=max).contains(&day).then_some((year, month, day))
}

pub(crate) fn flight(scope: &Scope) -> glory::ui::Result {
    let round = scope.cage(false);
    let depart = scope.cage("01.12.2026".to_owned());
    let return_on = scope.cage("04.12.2026".to_owned());
    let confirmation = scope.cage(String::new());
    let valid = scope.bond(move || {
        date(&depart.get()).is_some_and(|start| {
            !round.get() || date(&return_on.get()).is_some_and(|end| end >= start)
        })
    });
    section(
        scope,
        "Flight Booker",
        (
            row().fill((
                action("One-way flight", move || round.revise(|r| *r = false)),
                action("Return flight", move || round.revise(|r| *r = true)),
            )),
            field("Departure date (DD.MM.YYYY)", depart, move |value| {
                depart.revise(|v| *v = value)
            }),
            field("Return date (DD.MM.YYYY)", return_on, move |value| {
                return_on.revise(|v| *v = value)
            })
            .enabled(round),
            action("Book", move || {
                if !valid.get_untracked() {
                    return;
                }
                let start = depart.get_untracked();
                let message = if round.get_untracked() {
                    format!(
                        "Booked return flight from {start} to {}",
                        return_on.get_untracked()
                    )
                } else {
                    format!("Booked one-way flight on {start}")
                };
                confirmation.revise(|v| *v = message);
            })
            .enabled(valid),
            text().content(confirmation),
        ),
    )
}

pub(crate) fn timer(scope: &Scope) -> glory::ui::Result {
    let start = scope.cage(Instant::now());
    let elapsed = scope.cage(0usize);
    let duration = scope.cage(10usize);
    let duration_text = scope.cage("10".to_owned());
    scope.spawn_background(async move {
        loop {
            futures_timer::Delay::new(Duration::from_millis(100)).await;
            let next = start.get_untracked().elapsed().as_millis() as usize / 100;
            let target = next.min(duration.get_untracked() * 10);
            if target != elapsed.get_untracked() {
                elapsed.revise(|n| *n = target);
            }
        }
    })?;
    let status =
        scope.bond(move || format!("{:.1} / {} s", elapsed.get() as f64 / 10., duration.get()));
    section(
        scope,
        "Timer",
        row().fill((
            text().content(status),
            field("Duration in seconds", duration_text, move |value| {
                if let Ok(n) = value.parse::<usize>() {
                    duration.revise(|current| *current = n.clamp(1, 3600));
                }
                duration_text.revise(|current| *current = value);
            }),
            action("Reset", move || start.revise(|v| *v = Instant::now())),
        )),
    )
}

#[derive(Clone)]
struct Person {
    id: u64,
    name: String,
    surname: String,
}

pub(crate) fn crud(scope: &Scope) -> glory::ui::Result {
    let people = scope.cage(Vec::<Person>::new());
    let next_id = scope.cage(0u64);
    let selected = scope.cage(None);
    let prefix = scope.cage(String::new());
    let name = scope.cage(String::new());
    let surname = scope.cage(String::new());
    let visible = scope.bond(move || {
        let prefix = prefix.get().to_lowercase();
        people.with(|items| {
            items
                .iter()
                .filter(|person| person.surname.to_lowercase().starts_with(&prefix))
                .cloned()
                .collect::<Vec<_>>()
        })
    });
    section(
        scope,
        "CRUD",
        (
            field("Filter surname", prefix, move |value| {
                prefix.revise(|v| *v = value)
            }),
            col().fill(each(visible).key(|p| p.id).children(move |entry| {
                let person = entry.value;
                action(
                    person.map(|p| format!("{}, {}", p.surname, p.name)),
                    move || {
                        let item = person.get_untracked();
                        selected.revise(|v| *v = Some(item.id));
                        name.revise(|v| *v = item.name);
                        surname.revise(|v| *v = item.surname);
                    },
                )
            })),
            row().fill((
                field("Name", name, move |value| name.revise(|v| *v = value)),
                field("Surname", surname, move |value| {
                    surname.revise(|v| *v = value)
                }),
            )),
            row().fill((
                action("Create", move || {
                    let id = next_id.revise(|n| {
                        *n += 1;
                        *n
                    });
                    people.revise(|items| {
                        items.push(Person {
                            id,
                            name: name.get_untracked(),
                            surname: surname.get_untracked(),
                        })
                    });
                }),
                action("Update", move || {
                    people.revise(|items| {
                        if let Some(item) = items
                            .iter_mut()
                            .find(|p| Some(p.id) == selected.get_untracked())
                        {
                            item.name = name.get_untracked();
                            item.surname = surname.get_untracked();
                        }
                    })
                })
                .enabled(selected.map(Option::is_some)),
                action("Delete", move || {
                    let id = selected.revise(Option::take);
                    people.revise(|items| items.retain(|p| Some(p.id) != id));
                })
                .enabled(selected.map(Option::is_some)),
            )),
        ),
    )
}

#[derive(Clone)]
struct Circle {
    id: u64,
    x: f64,
    y: f64,
    radius: f64,
}

pub(crate) fn circles(scope: &Scope) -> glory::ui::Result {
    let circles = scope.cage(Vec::<Circle>::new());
    let undo = scope.cage(Vec::<Vec<Circle>>::new());
    let redo = scope.cage(Vec::<Vec<Circle>>::new());
    let next_id = scope.cage(0u64);
    let selected = scope.cage(None);
    let radius = scope.cage("20".to_owned());
    let remember = move || {
        undo.revise(|items| items.push(circles.get_untracked()));
        redo.revise(Vec::clear);
    };
    let canvas = view()
        .class("drawing")
        .on(EventKind::PlotPointer, move |event| {
            let Event::PlotPointer { pointer, .. } = event else {
                return;
            };
            if pointer.phase != PlotPointerPhase::Down {
                return;
            }
            let near = circles.with(|items| {
                items
                    .iter()
                    .rev()
                    .find(|circle| {
                        (circle.x - pointer.x).hypot(circle.y - pointer.y) <= circle.radius
                    })
                    .cloned()
            });
            if let Some(circle) = near {
                selected.revise(|v| *v = Some(circle.id));
                radius.revise(|v| *v = circle.radius.to_string());
            } else {
                remember();
                let id = next_id.revise(|n| {
                    *n += 1;
                    *n
                });
                circles.revise(|items| {
                    items.push(Circle {
                        id,
                        x: pointer.x,
                        y: pointer.y,
                        radius: 20.,
                    })
                });
                selected.revise(|v| *v = Some(id));
                radius.revise(|v| *v = "20".into());
            }
        })
        .fill(
            each(circles)
                .key(|circle| circle.id)
                .children(move |entry| {
                    let circle = entry.value;
                    view()
                        .class(circle.map(move |circle| {
                            if Some(circle.id) == selected.get() {
                                "circle selected-circle".into()
                            } else {
                                "circle".into()
                            }
                        }))
                        .style(circle.map(|circle| {
                            Style::new()
                                .position(Position::Absolute)
                                .left(Length::Px(circle.x - circle.radius))
                                .top(Length::Px(circle.y - circle.radius))
                                .width(Length::Px(circle.radius * 2.))
                                .height(Length::Px(circle.radius * 2.))
                                .radius(circle.radius)
                        }))
                }),
        );
    section(
        scope,
        "Circle Drawer",
        (
            row().fill((
                action("Undo", move || {
                    if let Some(next) = undo.revise(Vec::pop) {
                        redo.revise(|items| items.push(circles.get_untracked()));
                        circles.revise(|v| *v = next);
                        selected.revise(|v| *v = None);
                    }
                })
                .enabled(undo.map(|v| !v.is_empty())),
                action("Redo", move || {
                    if let Some(next) = redo.revise(Vec::pop) {
                        undo.revise(|items| items.push(circles.get_untracked()));
                        circles.revise(|v| *v = next);
                        selected.revise(|v| *v = None);
                    }
                })
                .enabled(redo.map(|v| !v.is_empty())),
                field("Selected circle radius", radius, move |value| {
                    radius.revise(|v| *v = value)
                }),
                action("Resize", move || {
                    if let Ok(value) = radius.get_untracked().parse::<f64>()
                        && value.is_finite()
                        && let Some(id) = selected.get_untracked()
                    {
                        remember();
                        circles.revise(|items| {
                            if let Some(circle) = items.iter_mut().find(|circle| circle.id == id) {
                                circle.radius = value.clamp(1., 240.);
                            }
                        });
                    }
                })
                .enabled(selected.map(Option::is_some)),
            )),
            canvas,
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::date;
    #[test]
    fn validates_leap_days_and_rejects_invalid_months() {
        assert_eq!(date("29.02.2028"), Some((2028, 2, 29)));
        assert_eq!(date("29.02.2100"), None);
        assert_eq!(date("01.13.2027"), None);
    }
}
