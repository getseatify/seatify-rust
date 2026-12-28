use serde::Serialize;

use crate::system;

#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct DetailOptions {
    pub(crate) omit_platform: bool,
    pub(crate) include_model: bool,
    pub(crate) include_locale: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct DeviceDetails {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) platform: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) platform_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) arch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) model: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub(crate) struct AppDetails {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) build: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) locale: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Details {
    pub(crate) device: DeviceDetails,
    pub(crate) app: AppDetails,
}

impl Details {
    pub(crate) fn read(
        options: DetailOptions,
        app_version: Option<String>,
        app_build: Option<String>,
    ) -> Self {
        let read = |included: bool, value: fn() -> Option<String>| {
            included.then(value).flatten().and_then(|text| {
                let text = text.trim();
                (!text.is_empty()).then(|| text.to_owned())
            })
        };
        let platform = !options.omit_platform;

        Self {
            device: DeviceDetails {
                platform: platform.then_some(system::PLATFORM),
                platform_version: read(platform, system::read_platform_version),
                arch: read(platform, system::read_architecture),
                model: read(options.include_model, system::read_model),
            },
            app: AppDetails {
                version: app_version,
                build: app_build,
                locale: read(options.include_locale, system::read_locale),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NO_PLATFORM: DetailOptions = DetailOptions {
        omit_platform: true,
        include_model: false,
        include_locale: false,
    };

    #[test]
    fn each_option_sets_only_its_own_details() {
        assert_eq!(Details::read(NO_PLATFORM, None, None), Details::default());

        let app = Details::read(NO_PLATFORM, Some("2.4.1".into()), Some("812".into()));
        assert_eq!(app.device, DeviceDetails::default());
        assert_eq!(app.app.version.as_deref(), Some("2.4.1"));
        assert_eq!(app.app.build.as_deref(), Some("812"));

        let platform = Details::read(DetailOptions::default(), None, None);
        assert_eq!(platform.device.platform, Some(system::PLATFORM));
        assert_eq!(platform.device.model, None);
        assert_eq!(platform.app, AppDetails::default());

        let optional = DetailOptions {
            include_model: true,
            include_locale: true,
            ..NO_PLATFORM
        };
        let optional = Details::read(optional, None, None);
        assert_eq!(optional.device.platform, None);
        assert_eq!(
            optional.device.model.is_some(),
            system::read_model().is_some_and(|model| !model.trim().is_empty())
        );
        assert_eq!(optional.app.locale, system::read_locale());
    }

    #[test]
    fn the_system_reports_its_version_and_its_architecture() {
        let details = Details::read(DetailOptions::default(), None, None).device;

        assert!(details.platform_version.is_some());
        assert!(
            ["amd64", "arm64", "x86", "arm"].contains(&details.arch.as_deref().unwrap()),
            "{details:?}"
        );
    }
}
