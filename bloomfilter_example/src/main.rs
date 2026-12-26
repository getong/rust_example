use bloomfilter::Bloom;

fn main() {
  let num_items = 100000;
  let fp_rate = 0.001;

  let mut bloom = Bloom::new_for_fp_rate(num_items, fp_rate).unwrap();
  bloom.set(&10); // insert 10 in the bloom filter
  bloom.check(&10); // return true
  bloom.check(&20); // return false
}
