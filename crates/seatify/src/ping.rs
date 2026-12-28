use serde::Deserialize;
use time::OffsetDateTime;

/// The answer of [`LicenseClient::ping`].
///
/// [`LicenseClient::ping`]: crate::LicenseClient::ping
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub struct Ping {
    /// The product that the publishable key belongs to.
    pub product: Product,

    /// The date on which the License API signed the answer.
    pub signed_at: OffsetDateTime,
}

/// The product of a publishable key.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[non_exhaustive]
pub struct Product {
    /// The ID of the product.
    pub id: String,

    /// The name of the product, such as "Atlas Server".
    pub name: String,

    /// The code of the product, such as "ATLAS".
    pub code: String,
}

#[derive(Deserialize)]
pub(crate) struct PingAnswer {
    pub(crate) product: Product,
}
