from typing import Annotated

from fastapi import Depends, Request

from .schema import Consignment


def records(request: Request) -> dict[str, Consignment]:
    return request.app.state.manifest


Freight = Annotated[dict[str, Consignment], Depends(records)]


def active_records(entries: Freight) -> dict[str, Consignment]:
    return entries


Active = Annotated[dict[str, Consignment], Depends(active_records)]
