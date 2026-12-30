//! The objects a process serves: their methods, each a typed async handler.

use std::fmt;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::time::Duration;

use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::bus::Bus;
use crate::policy::Policy;
#[cfg(feature = "schema")]
use crate::schema::MethodSchema;
use crate::schema::WireSchema;
use crate::status::Status;
use crate::{from_table_bytes, to_table_bytes};

/// How long a call may take unless its method says otherwise: rpcd's own
/// default for its plugins.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(30);

/// Why a handler failed: the status its caller gets, and what goes in the
/// log (ubus carries no message).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandlerError {
    status: Status,
    message: String,
}

impl HandlerError {
    /// A failure with this status.
    pub fn new(status: Status, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }

    /// [`Status::InvalidArgument`].
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new(Status::InvalidArgument, message)
    }

    /// [`Status::UnknownError`].
    pub fn unknown(message: impl Into<String>) -> Self {
        Self::new(Status::UnknownError, message)
    }

    /// What the caller gets.
    pub const fn status(&self) -> Status {
        self.status
    }
}

impl From<Status> for HandlerError {
    fn from(status: Status) -> Self {
        Self {
            status,
            message: String::new(),
        }
    }
}

impl fmt::Display for HandlerError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.message.is_empty() {
            write!(f, "{}", self.status)
        } else {
            write!(f, "{}: {}", self.status, self.message)
        }
    }
}

impl std::error::Error for HandlerError {}

/// A call being answered.
#[derive(Debug, Clone)]
pub struct Call {
    pub(crate) object: Arc<str>,
    pub(crate) method: Arc<str>,
    pub(crate) session: Option<String>,
    pub(crate) bus: Bus,
}

impl Call {
    /// The object called.
    pub fn object(&self) -> &str {
        &self.object
    }

    /// The method called.
    pub fn method(&self) -> &str {
        &self.method
    }

    /// The caller's session, when the call came through uhttpd.
    pub fn session(&self) -> Option<&str> {
        self.session.as_deref()
    }

    /// The bus, for calls of one's own.
    pub const fn bus(&self) -> &Bus {
        &self.bus
    }
}

/// The reply's table, or why there is none.
pub(crate) type Outcome = Result<Vec<u8>, HandlerError>;
type BoxFuture = Pin<Box<dyn Future<Output = Outcome> + Send>>;
pub(crate) type HandlerFn = dyn Fn(Call, Vec<u8>) -> BoxFuture + Send + Sync;

/// One method.
pub(crate) struct Method {
    pub(crate) name: Arc<str>,
    pub(crate) policy: &'static Policy,
    pub(crate) timeout: Duration,
    pub(crate) handler: Arc<HandlerFn>,
    #[cfg(feature = "schema")]
    pub(crate) schema: MethodSchema,
}

impl fmt::Debug for Method {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Method")
            .field("name", &self.name)
            .field("policy", &self.policy)
            .field("timeout", &self.timeout)
            .finish_non_exhaustive()
    }
}

/// An object: a name and its methods.
#[derive(Debug)]
pub struct Object {
    pub(crate) name: Arc<str>,
    pub(crate) methods: Vec<Method>,
}

/// No arguments.
pub const NO_ARGS: &Policy = &[];

impl Object {
    /// An object with no methods yet.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: Arc::from(name.into()),
            methods: Vec::new(),
        }
    }

    /// Its name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The same object under another name, to serve it beside its current
    /// owner.
    #[must_use]
    pub fn renamed(mut self, name: impl Into<String>) -> Self {
        self.name = Arc::from(name.into());
        self
    }

    /// The names of its methods.
    pub fn method_names(&self) -> impl Iterator<Item = &str> {
        self.methods.iter().map(|m| &*m.name)
    }

    /// Adds a method, answered within [`DEFAULT_TIMEOUT`]. Its arguments
    /// are checked against `policy` before `handler` runs (see
    /// [`crate::policy`]) and then read as `A`; its reply is `R` written as
    /// a table.
    #[must_use]
    pub fn method<A, R, F, Fut>(self, name: &str, policy: &'static Policy, handler: F) -> Self
    where
        A: DeserializeOwned + WireSchema + Send + 'static,
        R: Serialize + WireSchema + Send + 'static,
        F: Fn(Call, A) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<R, HandlerError>> + Send + 'static,
    {
        self.method_with_timeout(name, policy, DEFAULT_TIMEOUT, handler)
    }

    /// [`Self::method`] for a handler on shared state: each call gets its
    /// own handle on `state` (`|s, call, args| async move { … }`).
    #[must_use]
    pub fn method_on<S, A, R, F, Fut>(
        self,
        state: &Arc<S>,
        name: &str,
        policy: &'static Policy,
        handler: F,
    ) -> Self
    where
        S: Send + Sync + 'static,
        A: DeserializeOwned + WireSchema + Send + 'static,
        R: Serialize + WireSchema + Send + 'static,
        F: Fn(Arc<S>, Call, A) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<R, HandlerError>> + Send + 'static,
    {
        self.method_on_with_timeout(state, name, policy, DEFAULT_TIMEOUT, handler)
    }

    /// [`Self::method_on`] with a deadline of its own.
    #[must_use]
    pub fn method_on_with_timeout<S, A, R, F, Fut>(
        self,
        state: &Arc<S>,
        name: &str,
        policy: &'static Policy,
        timeout: Duration,
        handler: F,
    ) -> Self
    where
        S: Send + Sync + 'static,
        A: DeserializeOwned + WireSchema + Send + 'static,
        R: Serialize + WireSchema + Send + 'static,
        F: Fn(Arc<S>, Call, A) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<R, HandlerError>> + Send + 'static,
    {
        let state = Arc::clone(state);
        self.method_with_timeout(name, policy, timeout, move |call, args| {
            handler(Arc::clone(&state), call, args)
        })
    }

    /// [`Self::method`] with a deadline of its own.
    #[must_use]
    pub fn method_with_timeout<A, R, F, Fut>(
        mut self,
        name: &str,
        policy: &'static Policy,
        timeout: Duration,
        handler: F,
    ) -> Self
    where
        A: DeserializeOwned + WireSchema + Send + 'static,
        R: Serialize + WireSchema + Send + 'static,
        F: Fn(Call, A) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<R, HandlerError>> + Send + 'static,
    {
        let handler = Arc::new(handler);
        let wrapped = move |call: Call, data: Vec<u8>| -> BoxFuture {
            let handler = Arc::clone(&handler);
            Box::pin(async move {
                let args: A =
                    from_table_bytes(&data).map_err(|e| HandlerError::invalid(e.to_string()))?;
                let reply = handler(call, args).await?;
                to_table_bytes(&reply).map_err(|e| HandlerError::unknown(format!("reply: {e}")))
            })
        };
        self.methods.push(Method {
            name: Arc::from(name),
            policy,
            timeout,
            handler: Arc::new(wrapped),
            #[cfg(feature = "schema")]
            schema: MethodSchema::of::<A, R>(),
        });
        self
    }
}

// FakeUbusd needs Unix-domain sockets, which Miri cannot open.
#[cfg(test)]
#[cfg(not(miri))]
mod tests {
    use std::future::ready;

    use serde_json::{Value, json};

    use super::*;
    use crate::policy::ArgType;
    use crate::testing::Served;

    #[tokio::test]
    async fn a_handler_knows_who_calls_what_and_can_call_others() {
        let who = Object::new("who")
            .method("am_i", &[("n", ArgType::Int32)], |call, args: Value| {
                ready(Ok::<_, HandlerError>(json!({
                    "object": call.object(),
                    "method": call.method(),
                    "session": call.session(),
                    "args": args,
                })))
            })
            .method("asks", NO_ARGS, |call, (): ()| async move {
                let args = json!({"n": 1});
                let reply: Value = call.bus().call("who", "am_i", &args).await?;
                Ok::<_, HandlerError>(reply)
            })
            .renamed("who.else");
        assert_eq!(who.name(), "who.else");
        assert_eq!(who.method_names().collect::<Vec<_>>(), ["am_i", "asks"]);
        let shown = format!("{who:?}");
        assert!(shown.contains("am_i") && shown.contains("30s"), "{shown}");
        let served = Served::new(vec![who.renamed("who")]).await.unwrap();
        let reply = served
            .call("who", "am_i", json!({"n": 2, "ubus_rpc_session": "s1"}))
            .await;
        assert_eq!(
            reply,
            Ok(json!({"object": "who", "method": "am_i", "session": "s1", "args": {"n": 2}}))
        );
        let through = served.call("who", "asks", json!({})).await.unwrap();
        assert_eq!(through["args"], json!({"n": 1}));
        assert_eq!(through["session"], Value::Null);
    }

    #[tokio::test]
    async fn arguments_the_handler_cant_use_and_replies_that_are_no_table() {
        #[derive(serde::Deserialize)]
        #[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
        struct Small {
            n: u8,
        }
        let odd = Object::new("odd").method("n", &[("n", ArgType::Int32)], |_, args: Small| {
            ready(Ok::<_, HandlerError>(json!(args.n)))
        });
        let served = Served::new(vec![odd]).await.unwrap();
        let too_big = served.call("odd", "n", json!({"n": 300})).await;
        assert_eq!(too_big, Err(Status::InvalidArgument));
        let no_table = served.call("odd", "n", json!({"n": 3})).await;
        assert_eq!(no_table, Err(Status::UnknownError));
    }

    #[test]
    fn the_log_gets_the_reason_with_the_status() {
        let why = HandlerError::new(Status::NotSupported, "no radio");
        assert_eq!(why.to_string(), "operation not supported: no radio");
        assert_eq!(why.status(), Status::NotSupported);
        assert_eq!(
            HandlerError::from(Status::NotFound).to_string(),
            "not found"
        );
    }
}
