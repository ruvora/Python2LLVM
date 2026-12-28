from pydantic import BaseModel, Field


class PackageMark(BaseModel):
    text: str = Field(min_length=2)
    comment: str | None = None


class Consignment(BaseModel):
    mark: PackageMark
    units: int = Field(ge=1, alias="pieces")


class Receipt(BaseModel):
    bay: str
    label: str
    units: int
