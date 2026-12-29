//! Build errors that name the field at fault (Doc 05 §4).

use core::fmt;

use otf_2d_engine_scene::EncodeError;

/// Why a drawing did not build, and where.
///
/// `field` is the path to the bad value in the drawing, as a JS caller would
/// write it: `steps[3].style.opacity`. Nothing was added to the scene.
#[derive(Debug, Clone, PartialEq)]
pub struct BuildError {
    pub field: String,
    pub problem: Problem,
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.field, self.problem)
    }
}

impl std::error::Error for BuildError {}

/// What is wrong with a field.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum Problem {
    /// `NaN` or infinite.
    NotFinite,
    /// Below zero where only zero or more makes sense.
    Negative,
    /// Zero or below where only more than zero makes sense.
    NotPositive,
    /// Outside `0..=1`.
    NotAFraction,
    /// A line needs at least two points.
    TooFewPoints,
    /// A line is stroked only.
    FillOnLine,
    /// A box shadow on a step that is not a box: only a rect and a text
    /// box have one.
    ShadowOnStep {
        /// The kind of step, as `Step` names it, in lower case.
        step: &'static str,
    },
    /// A gradient needs at least one stop.
    NoStops,
    /// A text box's mode paints with something its style does not have.
    ModeNeeds { what: &'static str },
    /// Something no pattern can hold: a tag.
    NotInPattern { what: &'static str },
    /// Something an uncoloured pattern cannot hold: it takes its colour from
    /// the fill that uses it.
    NotInUncolored { what: &'static str },
    /// An uncoloured pattern used without a colour.
    NoPatternColor,
    /// A colour given for a pattern that has its own.
    ColorOnPattern,
    /// A name that must not be empty, such as a spot colour's.
    Empty,
    /// Not the shape of a BCP 47 language tag, such as `en` or `sr-Latn`.
    NotALanguage,
    /// A tag with neither a role nor an ID. `alt` and `lang` only qualify
    /// one, and an empty string does not count as a role or an ID.
    EmptyTag,
    /// A string that does not parse, such as SVG path data.
    Syntax { offset: usize, reason: &'static str },
    /// An `Image` step names an image the resources do not have, or one
    /// with no pixels.
    NoImage,
    /// A gradient stop's offset is below the one before it.
    StopsOutOfOrder,
    /// More of something than [`Limits`](crate::Limits) allows.
    TooMany { limit: usize },
    /// Groups nested deeper than [`Limits`](crate::Limits) allows, or than
    /// [`Limits::MAX_DEPTH`](crate::Limits::MAX_DEPTH), the scene's own bound.
    TooDeep { limit: usize },
    /// Outside the range the field allows, such as a font weight outside
    /// `1..=1000`.
    OutOfRange { min: f32, max: f32 },
    /// A text box's padding leaves no room for text: its width or height is
    /// less than twice the padding.
    NoRoom,
    /// No font in the resources matches any family a text box lists, or
    /// the resources have no fonts.
    NoFont,
    /// Laying out a text box takes more steps than
    /// [`Limits::text_work`](crate::Limits::text_work) allows.
    TooMuchWork { limit: u64 },
    /// A font the text box matched cannot be used, or its text cannot be
    /// laid out; the message says why.
    Text(String),
    /// The scene refused the step. A drawing that passed validation meets
    /// this only when the scene is out of room.
    Encode(EncodeError),
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Problem::NotFinite => f.write_str("must be a finite number"),
            Problem::Negative => f.write_str("must not be negative"),
            Problem::NotPositive => f.write_str("must be greater than 0"),
            Problem::NotAFraction => f.write_str("must be between 0 and 1"),
            Problem::TooFewPoints => f.write_str("needs at least 2 points"),
            Problem::FillOnLine => f.write_str("a line has no fill; use a stroke"),
            Problem::ShadowOnStep { step } => {
                write!(
                    f,
                    "a step of kind `{step}` has no box shadow; only `rect` and `text` do"
                )
            }
            Problem::NoStops => f.write_str("needs at least 1 stop"),
            Problem::ModeNeeds { what } => write!(f, "the text's mode needs a {what}"),
            Problem::NotInPattern { what } => {
                write!(f, "a pattern cannot hold a {what}")
            }
            Problem::NotInUncolored { what } => {
                write!(f, "an uncoloured pattern cannot hold a step with {what}")
            }
            Problem::NoPatternColor => f.write_str("an uncoloured pattern needs a color"),
            Problem::ColorOnPattern => f.write_str("the pattern has its own colours"),
            Problem::Empty => f.write_str("must not be empty"),
            Problem::NotALanguage => f.write_str("is not a language tag"),
            Problem::EmptyTag => f.write_str("a tag needs a role or an id"),
            Problem::Syntax { offset, reason } => write!(f, "{reason} at byte {offset}"),
            Problem::NoImage => f.write_str("no such image, or it has no pixels"),
            Problem::StopsOutOfOrder => {
                f.write_str("stop offsets must not decrease along the list")
            }
            Problem::TooMany { limit } => write!(f, "more than the limit of {limit}"),
            Problem::TooDeep { limit } => {
                write!(f, "groups nest deeper than the limit of {limit}")
            }
            Problem::OutOfRange { min, max } => write!(f, "must be between {min} and {max}"),
            Problem::NoRoom => f.write_str("leaves no room for text inside the padding"),
            Problem::NoFont => f.write_str("no font in the resources matches"),
            Problem::TooMuchWork { limit } => {
                write!(f, "takes more than the limit of {limit} steps to lay out")
            }
            Problem::Text(reason) => f.write_str(reason),
            Problem::Encode(error) => write!(f, "the scene refused it: {error}"),
        }
    }
}

/// Where in the drawing a check is, as a list on the stack: no allocation
/// until an error needs the path written out.
#[derive(Clone, Copy)]
pub(crate) struct Trail<'p> {
    parent: Option<&'p Trail<'p>>,
    part: Part,
}

#[derive(Clone, Copy)]
enum Part {
    Root,
    Field(&'static str),
    Index(usize),
}

impl<'p> Trail<'p> {
    pub(crate) const ROOT: Trail<'static> = Trail {
        parent: None,
        part: Part::Root,
    };

    pub(crate) fn field(&'p self, name: &'static str) -> Trail<'p> {
        Trail {
            parent: Some(self),
            part: Part::Field(name),
        }
    }

    pub(crate) fn index(&'p self, index: usize) -> Trail<'p> {
        Trail {
            parent: Some(self),
            part: Part::Index(index),
        }
    }

    pub(crate) fn error(&self, problem: Problem) -> BuildError {
        let mut parts = Vec::new();
        let mut at = Some(self);
        while let Some(trail) = at {
            parts.push(trail.part);
            at = trail.parent;
        }
        let mut field = String::new();
        for part in parts.iter().rev() {
            match *part {
                Part::Root => {}
                Part::Field(name) => {
                    if !field.is_empty() {
                        field.push('.');
                    }
                    field.push_str(name);
                }
                Part::Index(index) => {
                    field.push('[');
                    field.push_str(&index.to_string());
                    field.push(']');
                }
            }
        }
        BuildError { field, problem }
    }
}
