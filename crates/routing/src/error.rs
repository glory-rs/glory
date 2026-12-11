use std::fmt;

pub type Result<T = ()> = std::result::Result<T, Error>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    Definition(String),
    BadUrl(String),
    BadParams(String),
    UnknownRoute(String),
    WrongParamType,
    WrongRuntime,
    OverLimit(&'static str),
    NoMatch,
    OutsideBase,
    Blocked,
    Denied(u16),
    RedirectLoop,
    History(String),
    Unsupported(&'static str),
    StaleNavigation,
    Busy,
    WriteDuringCompute,
    Gone,
    AsyncRequired,
    Execution(glory_core::AccessError),
    Superseded,
    HydrationMismatch,
    ChunkLoad {
        route: crate::RouteId,
        message: String,
    },
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for Error {}
impl From<glory_core::AccessError> for Error {
    fn from(error: glory_core::AccessError) -> Self {
        match error {
            glory_core::AccessError::WriteDuringCompute => Self::WriteDuringCompute,
            glory_core::AccessError::WrongRuntime => Self::WrongRuntime,
            error @ (glory_core::AccessError::NoHost | glory_core::AccessError::Host(_)) => {
                Self::Execution(error)
            }
            _ => Self::Gone,
        }
    }
}
