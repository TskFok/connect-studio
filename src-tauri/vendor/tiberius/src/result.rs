pub use crate::tds::stream::{QueryItem, ResultMetadata};
use crate::{
    client::Connection,
    row::ColumnType,
    tds::{
        codec::TokenEnvChange,
        stream::{ReceivedToken, TokenStream},
    },
    Column, Row,
};
use futures_util::io::{AsyncRead, AsyncWrite};
use futures_util::stream::{BoxStream, TryStreamExt};
use std::{fmt::Debug, sync::Arc};

/// A result from a query execution, listing the number of affected rows.
///
/// If executing multiple queries, the resulting counts will be come separately,
/// marking the rows affected for each query.
///
/// # Example
///
/// ```no_run
/// # use tiberius::Config;
/// # use tokio_util::compat::TokioAsyncWriteCompatExt;
/// # use std::env;
/// # #[tokio::main]
/// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
/// # let c_str = env::var("TIBERIUS_TEST_CONNECTION_STRING").unwrap_or(
/// #     "server=tcp:localhost,1433;integratedSecurity=true;TrustServerCertificate=true".to_owned(),
/// # );
/// # let config = Config::from_ado_string(&c_str)?;
/// # let tcp = tokio::net::TcpStream::connect(config.get_addr()).await?;
/// # tcp.set_nodelay(true)?;
/// # let mut client = tiberius::Client::connect(config, tcp.compat_write()).await?;
/// let result = client
///     .execute(
///         "INSERT INTO #Test (id) VALUES (@P1); INSERT INTO #Test (id) VALUES (@P2, @P3)",
///         &[&1i32, &2i32, &3i32],
///     )
///     .await?;
///
/// assert_eq!(&[1, 2], result.rows_affected());
/// # Ok(())
/// # }
/// ```
///
/// [`Client`]: struct.Client.html
/// [`Rows`]: struct.Row.html
/// [`next_resultset`]: #method.next_resultset
#[derive(Debug)]
pub struct ExecuteResult {
    rows_affected: Vec<u64>,
}

impl<'a> ExecuteResult {
    pub(crate) async fn new<S: AsyncRead + AsyncWrite + Unpin + Send>(
        connection: &'a mut Connection<S>,
    ) -> crate::Result<Self> {
        let mut token_stream = TokenStream::new(connection).try_unfold();
        let mut rows_affected = Vec::new();

        while let Some(token) = token_stream.try_next().await? {
            match token {
                ReceivedToken::DoneProc(done) if done.is_final() => (),
                ReceivedToken::DoneProc(done) => rows_affected.push(done.rows()),
                ReceivedToken::DoneInProc(done) => rows_affected.push(done.rows()),
                ReceivedToken::Done(done) => rows_affected.push(done.rows()),
                _ => (),
            }
        }

        Ok(Self { rows_affected })
    }

    /// A slice of numbers of rows affected in the same order as the given
    /// queries.
    pub fn rows_affected(&self) -> &[u64] {
        self.rows_affected.as_slice()
    }

    /// Aggregates all resulting row counts into a sum.
    ///
    /// # Example
    ///
    /// ```no_run
    /// # use tiberius::Config;
    /// # use tokio_util::compat::TokioAsyncWriteCompatExt;
    /// # use std::env;
    /// # #[tokio::main]
    /// # async fn main() -> Result<(), Box<dyn std::error::Error>> {
    /// # let c_str = env::var("TIBERIUS_TEST_CONNECTION_STRING").unwrap_or(
    /// #     "server=tcp:localhost,1433;integratedSecurity=true;TrustServerCertificate=true".to_owned(),
    /// # );
    /// # let config = Config::from_ado_string(&c_str)?;
    /// # let tcp = tokio::net::TcpStream::connect(config.get_addr()).await?;
    /// # tcp.set_nodelay(true)?;
    /// # let mut client = tiberius::Client::connect(config, tcp.compat_write()).await?;
    /// let rows_affected = client
    ///     .execute(
    ///         "INSERT INTO #Test (id) VALUES (@P1); INSERT INTO #Test (id) VALUES (@P2, @P3)",
    ///         &[&1i32, &2i32, &3i32],
    ///     )
    ///     .await?;
    ///
    /// assert_eq!(3, rows_affected.total());
    /// # Ok(())
    /// # }
    pub fn total(self) -> u64 {
        self.rows_affected.into_iter().sum()
    }
}

impl IntoIterator for ExecuteResult {
    type Item = u64;
    type IntoIter = std::vec::IntoIter<Self::Item>;

    fn into_iter(self) -> Self::IntoIter {
        self.rows_affected.into_iter()
    }
}

/// A step in the response to [`Client::batch`].
///
/// [`Client::batch`]: struct.Client.html#method.batch
#[derive(Debug)]
pub enum BatchItem {
    /// A result set starts; its rows follow.
    Columns(Arc<Vec<Column>>),
    /// A row of the current result set.
    Row(Row),
    /// A statement finished.
    Done {
        /// The number of rows it returned or affected, if it reported one.
        rows: Option<u64>,
        /// Whether it was a `SELECT` (without `INTO`), including `SELECT @x = ...`.
        select: bool,
    },
    /// A statement failed. The error is returned at the end of the stream.
    Error,
    /// A transaction was opened.
    BeginTransaction,
    /// The transaction was committed.
    CommitTransaction,
    /// The transaction was rolled back, by the batch or by the server after an error.
    RollbackTransaction,
}

pub(crate) fn batch_items(
    tokens: BoxStream<'_, crate::Result<ReceivedToken>>,
) -> BoxStream<'_, crate::Result<BatchItem>> {
    let mut columns = Arc::new(Vec::new());
    let mut result_index = None;
    Box::pin(tokens.try_filter_map(move |token| {
        let item = match token {
            ReceivedToken::NewResultset(meta) => {
                columns = Arc::new(
                    meta.columns
                        .iter()
                        .map(|column| Column {
                            name: column.col_name.to_string(),
                            column_type: ColumnType::from(&column.base.ty),
                        })
                        .collect(),
                );
                result_index = Some(result_index.map_or(0, |index| index + 1));
                Some(BatchItem::Columns(columns.clone()))
            }
            ReceivedToken::Row(data) => Some(BatchItem::Row(Row {
                columns: columns.clone(),
                data,
                result_index: result_index.unwrap_or_default(),
            })),
            ReceivedToken::DoneProc(done) if done.is_final() => None,
            ReceivedToken::Done(done)
            | ReceivedToken::DoneInProc(done)
            | ReceivedToken::DoneProc(done) => Some(BatchItem::Done {
                rows: done.reported_rows(),
                select: done.is_select(),
            }),
            ReceivedToken::Error(_) => Some(BatchItem::Error),
            ReceivedToken::EnvChange(TokenEnvChange::BeginTransaction(_)) => {
                Some(BatchItem::BeginTransaction)
            }
            ReceivedToken::EnvChange(TokenEnvChange::CommitTransaction) => {
                Some(BatchItem::CommitTransaction)
            }
            ReceivedToken::EnvChange(
                TokenEnvChange::RollbackTransaction | TokenEnvChange::DefectTransaction,
            ) => Some(BatchItem::RollbackTransaction),
            _ => None,
        };
        std::future::ready(Ok(item))
    }))
}
