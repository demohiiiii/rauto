use super::{
    ScheduleValidationError, default_enabled, default_timezone, parse_cron, parse_timezone,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TimerDefinition {
    pub name: String,
    pub cron_expression: String,
    #[serde(default = "default_timezone")]
    pub timezone: String,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
}

impl TimerDefinition {
    pub fn validate(&self) -> Result<(), ScheduleValidationError> {
        if self.name.trim().is_empty() {
            return Err(ScheduleValidationError::EmptyName);
        }
        if self.name.trim().chars().count() > 120 {
            return Err(ScheduleValidationError::NameTooLong);
        }
        parse_cron(&self.cron_expression)?;
        parse_timezone(&self.timezone)?;
        Ok(())
    }
    pub fn normalized(mut self) -> Self {
        self.name = self.name.trim().into();
        self.cron_expression = self.cron_expression.trim().into();
        self.timezone = self.timezone.trim().into();
        self
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredTimer {
    pub id: String,
    #[serde(flatten)]
    pub definition: TimerDefinition,
    pub reference_count: i64,
    pub created_at: String,
    pub updated_at: String,
}
