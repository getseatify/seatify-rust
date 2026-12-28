/// The cause of a store that failed. The manager returns it as the source of [`Error::StorageUnavailable`].
///
/// [`Error::StorageUnavailable`]: crate::Error::StorageUnavailable
pub type StoreError = Box<dyn std::error::Error + Send + Sync>;

/// Keeps the license of a [`LicenseManager`] on the device. The default store is a file that only the user can
/// read. Write your own store to keep the license in another place, such as a keychain.
///
/// One store holds the license of one product. Two copies of the application can use the store at the same
/// time, so a load must never return a part of a value. The manager calls the store on a thread for blocking
/// work.
///
/// [`LicenseManager`]: crate::LicenseManager
pub trait LicenseStore: Send + Sync {
    /// Returns the stored value, or `None` when no value is stored.
    ///
    /// # Errors
    ///
    /// Return an error when the value cannot be read.
    fn load(&self) -> Result<Option<Vec<u8>>, StoreError>;

    /// Replaces the stored value. The value contains the license key, so other users of the device must not be
    /// able to read it.
    ///
    /// # Errors
    ///
    /// Return an error when the value was not stored. The earlier value must then stay.
    fn save(&self, value: &[u8]) -> Result<(), StoreError>;

    /// Removes the stored value. The call succeeds when no value is stored.
    ///
    /// # Errors
    ///
    /// Return an error when the value was not removed.
    fn delete(&self) -> Result<(), StoreError>;
}
