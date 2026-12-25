use timely::dataflow::operators::*;

fn main() {
  timely::example(|scope| {
    (0 .. 10)
      .to_stream(scope)
      .container::<Vec<_>>()
      .inspect(|x| println!("seen: {:?}", x));
  });
}
