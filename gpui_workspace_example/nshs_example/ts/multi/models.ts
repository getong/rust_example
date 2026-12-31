export interface Price {
  amount: number;
  currency: string;
}

export class Money {
  constructor(public amount: number, public currency: string = "USD") {}

  add(other: Money): Money {
    if (other.currency !== this.currency) {
      throw new RangeError("currency mismatch");
    }
    return new Money(this.amount + other.amount, this.currency);
  }

  format(): string {
    return `${this.currency} ${this.amount.toFixed(2)}`;
  }
}

export function parsePrice(json: string): Price {
  return JSON.parse<Price>(json);
}
