//! Descriptors from server reflection (REQ-GRPC-01): `grpc.reflection.v1`, falling back
//! to `v1alpha` when the server does not implement v1.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use api_model::{GrpcRequest, NetworkSettings};
use secrets::SecretStore;
use tonic::metadata::MetadataMap;

use prost::Message as _;
use prost_reflect::DescriptorPool;
use prost_types::FileDescriptorProto;
use tonic::transport::Channel;
use tonic::{Code, Status};

use crate::descriptors::DescriptorError;
use crate::grpc_channel::{GrpcChannel, NotGrpc, Timeouts, Within};
use crate::unary::{self, GrpcError};

/// The reflection services describe themselves; they are not methods a user calls.
const REFLECTION_PACKAGE_PREFIX: &str = "grpc.reflection.";

/// Bounds the transitive walk: a hostile server could otherwise feed unbounded imports.
const MAX_FILES: usize = 4096;

/// One reflection question; both protocol versions share the shape.
enum Question {
    ListServices,
    FileContainingSymbol(String),
    FileByFilename(String),
}

/// One reflection answer, version-neutral.
enum Answer {
    Services(Vec<String>),
    Files(Vec<Vec<u8>>),
    Error { code: i32, message: String },
    Empty,
}

macro_rules! reflection_version {
    ($module:ident, $($pb:tt)+) => {
        mod $module {
            use futures::channel::mpsc;
            use futures::SinkExt as _;
            use tonic::codec::Streaming;
            use tonic::metadata::MetadataMap;
            use crate::grpc_channel::GrpcChannel;
            use tonic::{Request, Status};

            use $($pb)+::server_reflection_client::ServerReflectionClient;
            use $($pb)+::server_reflection_request::MessageRequest;
            use $($pb)+::server_reflection_response::MessageResponse;
            use $($pb)+::{ServerReflectionRequest, ServerReflectionResponse};

            use super::{Answer, Question};

            /// A reflection stream: questions are answered in order, one at a time.
            pub(super) struct Conversation {
                questions: mpsc::Sender<ServerReflectionRequest>,
                answers: Streaming<ServerReflectionResponse>,
            }

            impl Conversation {
                pub(super) async fn open(
                    channel: GrpcChannel,
                    metadata: MetadataMap,
                ) -> Result<Self, Status> {
                    let (questions, receiver) = mpsc::channel(1);
                    let mut conversation_questions = questions;
                    // The call's metadata and auth go on the reflection stream too: a
                    // server that guards reflection asks for the same credentials.
                    let mut client = ServerReflectionClient::with_interceptor(
                        channel,
                        move |mut request: Request<()>| {
                            *request.metadata_mut() = metadata.clone();
                            Ok(request)
                        },
                    );
                    // Ask first: tonic awaits response headers, which a server only
                    // sends once the stream has started.
                    let first = request(Question::ListServices);
                    let (sent, opened) = futures::join!(
                        conversation_questions.send(first),
                        client.server_reflection_info(receiver)
                    );
                    sent.map_err(|error| Status::internal(error.to_string()))?;
                    Ok(Self {
                        questions: conversation_questions,
                        answers: opened?.into_inner(),
                    })
                }

                /// The answer to the question already sent by `open`.
                pub(super) async fn first_answer(&mut self) -> Result<Answer, Status> {
                    self.receive().await
                }

                pub(super) async fn ask(&mut self, question: Question) -> Result<Answer, Status> {
                    self.questions
                        .send(request(question))
                        .await
                        .map_err(|error| Status::internal(error.to_string()))?;
                    self.receive().await
                }

                async fn receive(&mut self) -> Result<Answer, Status> {
                    let response = self
                        .answers
                        .message()
                        .await?
                        .ok_or_else(|| Status::unavailable("the reflection stream ended"))?;
                    Ok(match response.message_response {
                        Some(MessageResponse::ListServicesResponse(list)) => Answer::Services(
                            list.service.into_iter().map(|service| service.name).collect(),
                        ),
                        Some(MessageResponse::FileDescriptorResponse(files)) => {
                            Answer::Files(files.file_descriptor_proto)
                        }
                        Some(MessageResponse::ErrorResponse(error)) => Answer::Error {
                            code: error.error_code,
                            message: error.error_message,
                        },
                        Some(MessageResponse::AllExtensionNumbersResponse(_)) | None => {
                            Answer::Empty
                        }
                    })
                }
            }

            fn request(question: Question) -> ServerReflectionRequest {
                ServerReflectionRequest {
                    host: String::new(),
                    message_request: Some(match question {
                        Question::ListServices => MessageRequest::ListServices(String::new()),
                        Question::FileContainingSymbol(symbol) => {
                            MessageRequest::FileContainingSymbol(symbol)
                        }
                        Question::FileByFilename(name) => MessageRequest::FileByFilename(name),
                    }),
                }
            }
        }
    };
}

reflection_version!(v1, tonic_reflection::pb::v1);
reflection_version!(v1alpha, tonic_reflection::pb::v1alpha);

/// Either version's conversation.
enum Conversation {
    V1(v1::Conversation),
    V1Alpha(v1alpha::Conversation),
}

impl Conversation {
    async fn ask(&mut self, question: Question) -> Result<Answer, Status> {
        match self {
            Conversation::V1(conversation) => conversation.ask(question).await,
            Conversation::V1Alpha(conversation) => conversation.ask(question).await,
        }
    }
}

/// Lists the server's services and fetches their files, and every file they import,
/// into a pool, within the default [`Timeouts`]. A server serving neither reflection
/// version yields [`DescriptorError::ReflectionUnavailable`].
pub async fn load(channel: Channel) -> Result<DescriptorPool, DescriptorError> {
    load_with_metadata(channel, MetadataMap::new()).await
}

/// A reflection failure: the target could not be dialed, did not answer in time, or the
/// server's answer could not be turned into descriptors.
#[derive(Debug, thiserror::Error)]
pub enum ReflectionError {
    #[error(transparent)]
    Call(#[from] GrpcError),
    #[error(transparent)]
    Descriptors(#[from] DescriptorError),
    #[error(
        "{target} accepted the connection but didn't answer the reflection request within {}.",
        Within(*after)
    )]
    AnswerTimeout { target: String, after: Duration },
    #[error(
        "{target} didn't finish sending its service definitions within {}. If the server is slow, raise the request timeout in Settings.",
        Within(*after)
    )]
    Timeout { target: String, after: Duration },
}

/// [`load`] from `request`'s target, dialed exactly as a call dials it (the shared
/// network rules: proxy, CA bundle, client certificate, TLS verification) and with the
/// request's metadata and auth on the reflection stream, within the default
/// [`Timeouts`]. Must run on a tokio runtime.
pub async fn load_for_request(
    request: &GrpcRequest,
    network: &NetworkSettings,
    secrets: Option<Arc<dyn SecretStore>>,
) -> Result<DescriptorPool, ReflectionError> {
    load_for_request_within(request, network, secrets, Timeouts::default()).await
}

/// [`load_for_request`] within `timeouts`.
pub async fn load_for_request_within(
    request: &GrpcRequest,
    network: &NetworkSettings,
    secrets: Option<Arc<dyn SecretStore>>,
    timeouts: Timeouts,
) -> Result<DescriptorPool, ReflectionError> {
    let metadata = unary::metadata(request)?;
    let channel = unary::connect_within(request, network, secrets, timeouts.connect).await?;
    load_within(channel, metadata, timeouts).await
}

/// [`load`], sending `metadata` with the reflection stream.
pub async fn load_with_metadata(
    channel: Channel,
    metadata: MetadataMap,
) -> Result<DescriptorPool, DescriptorError> {
    let channel = GrpcChannel::new(channel, "the server");
    load_within(channel, metadata, Timeouts::default())
        .await
        .map_err(|error| match error {
            ReflectionError::Descriptors(error) => error,
            other => DescriptorError::Reflection {
                message: other.to_string(),
            },
        })
}

/// The reflection load over `channel`: each answer within `timeouts.answer`, all of it
/// within `timeouts.reflection`.
pub async fn load_within(
    channel: GrpcChannel,
    metadata: MetadataMap,
    timeouts: Timeouts,
) -> Result<DescriptorPool, ReflectionError> {
    let target = channel.target().to_string();
    match tokio::time::timeout(
        timeouts.reflection,
        converse(channel, metadata, timeouts.answer),
    )
    .await
    {
        Ok(result) => result,
        Err(_elapsed) => Err(ReflectionError::Timeout {
            target,
            after: timeouts.reflection,
        }),
    }
}

/// `answer`, which fails with [`ReflectionError::AnswerTimeout`] past `answer_timeout`.
async fn answered<T>(
    target: &str,
    answer_timeout: Duration,
    answer: impl Future<Output = Result<T, Status>>,
) -> Result<Result<T, Status>, ReflectionError> {
    tokio::time::timeout(answer_timeout, answer)
        .await
        .map_err(|_elapsed| ReflectionError::AnswerTimeout {
            target: target.to_string(),
            after: answer_timeout,
        })
}

async fn converse(
    channel: GrpcChannel,
    metadata: MetadataMap,
    answer_timeout: Duration,
) -> Result<DescriptorPool, ReflectionError> {
    let target = channel.target().to_string();
    let opened = answered(
        &target,
        answer_timeout,
        open_v1(channel.clone(), metadata.clone()),
    )
    .await?;
    let (mut conversation, services) = match opened {
        Ok(opened) => opened,
        Err(status)
            if status.code() == Code::Unimplemented && NotGrpc::behind(&status).is_none() =>
        {
            match answered(&target, answer_timeout, open_v1alpha(channel, metadata)).await? {
                Ok(opened) => opened,
                Err(status)
                    if status.code() == Code::Unimplemented
                        && NotGrpc::behind(&status).is_none() =>
                {
                    return Err(DescriptorError::ReflectionUnavailable.into());
                }
                Err(status) => return Err(status_failure(&status)),
            }
        }
        Err(status) => return Err(status_failure(&status)),
    };

    let mut files: BTreeMap<String, FileDescriptorProto> = BTreeMap::new();
    for service in services
        .iter()
        .filter(|service| !service.starts_with(REFLECTION_PACKAGE_PREFIX))
    {
        let answer = answered(
            &target,
            answer_timeout,
            conversation.ask(Question::FileContainingSymbol(service.clone())),
        )
        .await?
        .map_err(|status| status_failure(&status))?;
        add_files(answer, &mut files)?;
    }

    // Imports the server did not volunteer are asked for by name until none are missing.
    let mut requested: BTreeSet<String> = BTreeSet::new();
    loop {
        let missing: Vec<String> = files
            .values()
            .flat_map(|file| file.dependency.iter())
            .filter(|name| !files.contains_key(*name) && !requested.contains(*name))
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if missing.is_empty() {
            break;
        }
        for name in missing {
            requested.insert(name.clone());
            let answer = answered(
                &target,
                answer_timeout,
                conversation.ask(Question::FileByFilename(name)),
            )
            .await?
            .map_err(|status| status_failure(&status))?;
            add_files(answer, &mut files)?;
        }
    }

    let mut pool = DescriptorPool::new();
    pool.add_file_descriptor_protos(files.into_values())
        .map_err(|error| DescriptorError::Reflection {
            message: error.to_string(),
        })?;
    Ok(pool)
}

async fn open_v1(
    channel: GrpcChannel,
    metadata: MetadataMap,
) -> Result<(Conversation, Vec<String>), Status> {
    let mut conversation = v1::Conversation::open(channel, metadata).await?;
    let answer = conversation.first_answer().await?;
    Ok((Conversation::V1(conversation), services(answer)?))
}

async fn open_v1alpha(
    channel: GrpcChannel,
    metadata: MetadataMap,
) -> Result<(Conversation, Vec<String>), Status> {
    let mut conversation = v1alpha::Conversation::open(channel, metadata).await?;
    let answer = conversation.first_answer().await?;
    Ok((Conversation::V1Alpha(conversation), services(answer)?))
}

/// A failed reflection status: a non-gRPC answer says so; anything else keeps the
/// status's code and message.
fn status_failure(status: &Status) -> ReflectionError {
    match NotGrpc::behind(status) {
        Some(not_grpc) => ReflectionError::Call(GrpcError::NotGrpc(not_grpc)),
        None => ReflectionError::Descriptors(status_error(status)),
    }
}

fn services(answer: Answer) -> Result<Vec<String>, Status> {
    match answer {
        Answer::Services(services) => Ok(services),
        Answer::Error { code, message } => Err(Status::new(Code::from(code), message)),
        Answer::Files(_) | Answer::Empty => Err(Status::internal(
            "the server answered ListServices with something else",
        )),
    }
}

fn add_files(
    answer: Answer,
    files: &mut BTreeMap<String, FileDescriptorProto>,
) -> Result<(), DescriptorError> {
    match answer {
        Answer::Files(encoded) => {
            for bytes in encoded {
                let file = FileDescriptorProto::decode(bytes.as_slice()).map_err(|error| {
                    DescriptorError::Reflection {
                        message: format!("the server sent an invalid file descriptor: {error}"),
                    }
                })?;
                files.entry(file.name().to_string()).or_insert(file);
                if files.len() > MAX_FILES {
                    return Err(DescriptorError::Reflection {
                        message: format!("the server described more than {MAX_FILES} files"),
                    });
                }
            }
            Ok(())
        }
        Answer::Error { code, message } => Err(DescriptorError::Reflection {
            message: format!("{} ({message})", Code::from(code)),
        }),
        Answer::Services(_) | Answer::Empty => Err(DescriptorError::Reflection {
            message: "the server answered a file request with something else".into(),
        }),
    }
}

fn status_error(status: &Status) -> DescriptorError {
    DescriptorError::Reflection {
        message: format!("{}: {}", status.code(), status.message()),
    }
}

#[cfg(test)]
#[path = "reflection_tests.rs"]
mod tests;
