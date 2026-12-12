use crate::error::PostgresError;

pub(crate) trait IntColExt: Sized {
    type Int;
    type Map<U>;

    fn try_map<U>(
        self,
        convert: impl FnOnce(Self::Int) -> Result<U, PostgresError>,
    ) -> Result<Self::Map<U>, PostgresError>;

    fn to_i64(self, field: &str) -> Result<Self::Map<i64>, PostgresError>
    where
        i64: TryFrom<Self::Int>,
    {
        self.try_map(|value| i64::try_from(value).map_err(|_| out_of_range(field, "bigint")))
    }

    fn to_i32(self, field: &str) -> Result<Self::Map<i32>, PostgresError>
    where
        i32: TryFrom<Self::Int>,
    {
        self.try_map(|value| i32::try_from(value).map_err(|_| out_of_range(field, "integer")))
    }

    fn to_u64(self, field: &str) -> Result<Self::Map<u64>, PostgresError>
    where
        u64: TryFrom<Self::Int>,
    {
        self.try_map(|value| u64::try_from(value).map_err(|_| negative(field)))
    }

    fn to_u32(self, field: &str) -> Result<Self::Map<u32>, PostgresError>
    where
        u32: TryFrom<Self::Int>,
    {
        self.try_map(|value| u32::try_from(value).map_err(|_| negative(field)))
    }
}

fn out_of_range(field: &str, column: &str) -> PostgresError {
    PostgresError::internal_message(format!("{field} exceeds PostgreSQL {column} range"))
}

fn negative(field: &str) -> PostgresError {
    PostgresError::internal_message(format!("{field} cannot be negative"))
}

macro_rules! int_columns {
    ($($int:ty),+) => {$(
        impl IntColExt for $int {
            type Int = $int;
            type Map<U> = U;

            fn try_map<U>(
                self,
                convert: impl FnOnce($int) -> Result<U, PostgresError>,
            ) -> Result<U, PostgresError> {
                convert(self)
            }
        }
    )+};
}

int_columns!(i32, i64, u32, u64);

impl<T: IntColExt> IntColExt for Option<T> {
    type Int = T::Int;
    type Map<U> = Option<T::Map<U>>;

    fn try_map<U>(
        self,
        convert: impl FnOnce(T::Int) -> Result<U, PostgresError>,
    ) -> Result<Option<T::Map<U>>, PostgresError> {
        self.map(|value| value.try_map(convert)).transpose()
    }
}
