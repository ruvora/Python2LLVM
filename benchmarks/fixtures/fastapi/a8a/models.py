from pydantic import BaseModel, Field


class Details(BaseModel):
    label: str = Field(min_length=2)
    note: str | None = None


class CardInput(BaseModel):
    details: Details
    copies: int = Field(default=1, ge=1, alias="count")
    tags: list[str] = Field(default=[])


class CardView(BaseModel):
    key: str
    label: str
    count: int
