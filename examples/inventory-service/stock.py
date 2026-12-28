from typing import Annotated

from fastapi import APIRouter, Depends, HTTPException, Request
from pydantic import BaseModel

from .dependencies import visit

router = APIRouter()


class StockSnapshot(BaseModel):
    sku: str
    available: int


async def stock_snapshot(sku: str, request: Request) -> StockSnapshot:
    available = request.app.state.inventory.get(sku)
    if available is None:
        raise HTTPException(status_code=404, detail="unknown item")
    return StockSnapshot(sku=sku, available=available)


@router.get("/stock/{sku}", response_model=StockSnapshot)
def get_stock(snapshot: Annotated[StockSnapshot, Depends(stock_snapshot)],
              first: Annotated[int, Depends(visit)],
              second: Annotated[int, Depends(visit)],
              fresh: Annotated[int, Depends(visit, use_cache=False)]):
    return {"sku": snapshot.sku, "available": snapshot.available,
            "internal_visits": [first, second, fresh]}
