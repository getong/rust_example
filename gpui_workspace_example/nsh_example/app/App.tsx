
import { cleanup, computed, linkedSignal, mount, Scroll, signal, Text, View } from "nsh";
import { nativeComponent, nativeModule } from "nsh";
import { Button, Card, Stepper, TextField } from "./ui";

type Side = "buy" | "sell";
interface Order { id: number; side: Side; symbol: string; quantity: number; price: number; extended: boolean }
interface Position { symbol: string; shares: number }

interface Desk { symbol: string; price: number; orders: Order[]; positions: Position[] }


interface TradingApi {
  
  quote(symbol: string): number;
  
  select(symbol: string): void;
  
  placeOrder(symbol: string, quantity: number, side: Side, extended: boolean): Order;
  
  confirm(message: string): Promise<boolean>;
  
  on(event: "change", listener: (desk: Desk) => void): () => void;
}

const { Trading } = nativeModule<{ Trading: TradingApi }>("host/trading");


const HostSwitch = nativeComponent<{ label: string; checked: boolean }, { change: { checked: boolean } }>("host.switch", {
  props: ["label", "checked"],
  events: ["change"],
});


const HostWatchlist = nativeComponent<{ symbol: string }, { select: { symbol: string } }>("host.watchlist", {
  props: ["symbol"],
  events: ["select"],
});


const known = (symbol: string) => {
  try {
    Trading.quote(symbol);
    return true;
  } catch {
    return false;
  }
};

function App() {
  const desk = signal<Desk>({ symbol: "AAPL", price: Trading.quote("AAPL"), orders: [], positions: [] });
  cleanup(Trading.on("change", (snapshot) => desk.set(snapshot)));
  const draft = linkedSignal(() => desk().symbol);
  const extended = signal(false);
  const quantity = signal(10);
  const notional = computed(() => quantity() * desk().price);
  const error = signal("");
  
  const mine = signal<number[]>([]);

  function edit(value: string) {
    const symbol = value.toUpperCase();
    draft.set(symbol);
    if (known(symbol)) Trading.select(symbol);
  }

  async function place(side: Side) {
    const total = notional().toFixed(2);
    const verb = side === "buy" ? "Buy" : "Sell";
    try {
    if (!(await Trading.confirm(`${verb} ${quantity()} ${draft()} for about $${total}?`))) return;
      const order = Trading.placeOrder(draft(), quantity(), side, extended());
      mine.update((ids) => [...ids, order.id]);
      error.set("");
    } catch (event) {
      error.set((event as Error).message);
    }
  }

  const held = () => desk().positions.find((position) => position.symbol === desk().symbol)?.shares ?? 0;
  const muted = { opacity: 0.7 };
  return (
    <Scroll style={{ flex: 1 }}>
      <View style={{ padding: 16, gap: 12 }}>
        
        <Card>
          <View
            style={{ flexDirection: "row", flexWrap: "wrap", alignItems: "center", justifyContent: "space-between", gap: 8 }}
          >
            <HostWatchlist symbol={desk().symbol} onSelect={(event) => Trading.select(event.symbol)} style={{ height: 32 }} />
            <View style={{ alignItems: "flex-end" }}>
              <Text style={{ fontSize: 22, fontWeight: "600" }}>{`$${desk().price.toFixed(2)}`}</Text>
              <Text style={muted}>{`${desk().symbol} · held ${held()}`}</Text>
            </View>
          </View>
          <TextField label="Symbol" value={draft()} onChange={edit} />
          <View style={{ flexDirection: "row", alignItems: "center", justifyContent: "space-between" }}>
            <Text>Quantity</Text>
            <Stepper value={quantity()} min={1} max={1000} onChange={(value) => quantity.set(value)} />
          </View>
          <Text class="text-sm text-muted-foreground">{`Estimated total · $${notional().toFixed(2)}`}</Text>
          <HostSwitch
            label="Extended hours"
            checked={extended()}
            onChange={(event) => extended.set(event.checked)}
            style={{ alignSelf: "flex-start" }}
          />
          {error() ? <Text role="alert" style={{ fontWeight: "600" }}>{error()}</Text> : null}
          <View style={{ flexDirection: "row", gap: 8 }}>
            <View style={{ flex: 1 }}>
              <Button title="Buy" onPress={() => place("buy")} />
            </View>
            <View style={{ flex: 1 }}>
              <Button title="Sell" variant="danger" onPress={() => place("sell")} />
            </View>
          </View>
        </Card>
        <Card title="Desk orders, all tickets">
          {desk().orders.length === 0 ? (
            <Text style={muted}>None yet</Text>
          ) : (
            desk().orders.slice(0, 4).map((order) => (
              <Text>
                {`#${order.id} ${order.side === "buy" ? "Buy" : "Sell"} ${order.quantity} ${order.symbol}${order.extended ? " (extended)" : ""} · ${
                  mine().includes(order.id) ? "this ticket" : "another ticket"
                }`}
              </Text>
            ))
          )}
        </Card>
      </View>
    </Scroll>
  );
}

mount(App);
